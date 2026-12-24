//! `media-manifest`, a maintainer's tool: writes the list of blocks that the copy of macOS on the installer's USB
//! drive holds (crates/anathema-mediapack/data/macos.txt). Run it again when the pinned build or KDK changes.

use crate::media::{KDK_NAME, LIST_NAME};
use crate::{ev, fetch, Args};
use anathema_media::kdk::{extract, pin::KDK_27};
use anathema_media::readat::ReadAt;
use anathema_media::{blockstore, chunkindex, http, m27};
use anathema_mediapack::{hex, Manifest};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

/// Notes what is read: the directories of the package and the dmg are read while the plans are worked out and are not
/// in the plans themselves, and the installer must find them on the drive too.
struct Recorder {
    inner: Arc<blockstore::Store>,
    reads: Mutex<Vec<(u64, u64)>>,
}

impl ReadAt for Recorder {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read_at(offset, buf)?;
        self.reads.lock().unwrap().push((offset, offset + n as u64));
        Ok(n)
    }
    fn len(&self) -> u64 {
        self.inner.len()
    }
}

/// The blocks of `plan` and of everything read through `rec`, in file order, as `block` lines. `sha` gives a block's
/// checksum.
fn block_lines(rec: &Recorder, mut plan: Vec<(u64, u64)>, sha: impl Fn(usize, u64, u64) -> Result<[u8; 32]>) -> Result<String> {
    plan.extend(rec.reads.lock().unwrap().iter().copied());
    let mut blocks = rec.inner.blocks_for(&plan);
    blocks.sort_unstable();
    let mut out = String::new();
    for i in blocks {
        let (offset, len) = rec.inner.block_span(i);
        out += &format!("block {offset} {len} {}\n", hex(&sha(i, offset, len)?));
    }
    Ok(out)
}

pub fn run(a: &Args) -> Result<()> {
    let out = a.need("out")?;
    let own = a.path("cache").is_none();
    let cache = a.path("cache").unwrap_or_else(|| std::env::temp_dir().join(format!("anathema-media-manifest-{}", std::process::id())));
    let client = http::client()?;

    let p = fetch::find_product()?;
    let list_url = p.integrity.as_deref().context("Apple's catalog names no chunk list")?;
    let list_bytes = http::get_bytes(&client, list_url)?;
    let list = blockstore::chunklist(&list_bytes, p.size)?;
    ensure!(list_bytes.len() as u64 <= blockstore::PLAIN_BLOCK, "the chunk list is larger than one block");

    ev::log(format!("product {}: finding the parts of the package", p.id));
    let store = Arc::new(blockstore::Store::open(&cache.join(fetch::STORE_NAME), &p.url, Some(list.clone()))?);
    ensure!(store.len() == p.size, "the server's package is {} bytes, the catalog says {}", store.len(), p.size);
    let rec = Arc::new(Recorder { inner: store, reads: Mutex::default() });
    let parts: Vec<String> = crate::root::INPUT_PARTS.map(str::to_string).to_vec();
    let plan = m27::installer_plan(rec.clone(), &parts)?;
    fetch::license_text(rec.clone())?;
    let package = block_lines(&rec, plan, |i, _, _| Ok(list[i].1))?;

    let k = &KDK_27;
    let ix = chunkindex::find("kdk", KDK_NAME(), k.size).context("the pinned KDK has no chunk index")?;
    let kstore = Arc::new(blockstore::Store::open(&cache.join("kdk.store"), k.url, None)?);
    ensure!(kstore.len() == k.size, "the KDK on the server is not the pinned one");
    let plan = extract::index_plan(ix);
    ev::log("downloading the parts of the Kernel Debug Kit and checking them against its chunk index");
    let mut prog = ev::Progress::new("bytes");
    kstore.ensure(&plan, fetch::FETCH_CONNECTIONS, &mut |a, b| prog.at(a, b))?;
    let rec = Arc::new(Recorder { inner: kstore, reads: Mutex::default() });
    let tree = cache.join("kdk.tree");
    let _ = std::fs::remove_dir_all(&tree);
    // every needed chunk is checked here; no checksum is taken from bytes that did not pass
    extract::extract_indexed(rec.clone(), ix, &tree, &mut |_, _| {})?;
    let _ = std::fs::remove_dir_all(&tree);
    let kdk = block_lines(&rec, plan, |_, offset, len| Ok(Sha256::digest(rec.inner.read_vec(offset, len as usize)?).into()))?;

    let text = format!(
        "# made by `anathema-core media-manifest --out crates/anathema-mediapack/data/macos.txt`\nbuild {}\nproduct {}\n\
         file {} plain {} {LIST_NAME} {list_url}\nblock 0 {} {}\n\
         file {} {} {} {}\n{package}\
         file {} {} {} {}\n{kdk}",
        fetch::BUILD,
        p.id,
        list_bytes.len(),
        blockstore::PLAIN_BLOCK,
        list_bytes.len(),
        hex(&Sha256::digest(&list_bytes)),
        p.size,
        blockstore::layout_id(Some(&list)),
        fetch::PKG_NAME,
        p.url,
        k.size,
        blockstore::layout_id(None),
        KDK_NAME(),
        k.url,
    );
    let m = Manifest::parse(&text).map_err(anyhow::Error::msg)?;
    std::fs::write(out, &text).with_context(|| format!("writing {out}"))?;
    if own {
        let _ = std::fs::remove_dir_all(&cache);
    }
    ev::log(format!("{out}: {} blocks, {} bytes to download, a pack of {} bytes", m.blocks.len(), m.download_len(), m.pack_len));
    Ok(())
}

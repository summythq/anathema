#!/usr/bin/env python3
"""Writes THIRD_PARTY_CRATES.txt: the licence texts of the Rust crates compiled into what a bundle ships
(anathema-core for Linux and Windows, m27aot, the UEFI loader) and a release archive holds (anathema-setup and
anathema-esp, both from anathema-setup, for Linux, macOS and Windows). Reads them from the crates' own sources through
`cargo metadata`; no other tool. `anathema-core licenses` embeds the file, and CI fails when it is out of date.
Usage: tools/notices/crates.py [--check]"""
import html, json, os, re, subprocess, sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
OUT = os.path.join(ROOT, "THIRD_PARTY_CRATES.txt")
# (manifest, package, target it is built for)
BINARIES = [
    ("Cargo.toml", "anathema-core", "x86_64-unknown-linux-musl"),
    ("Cargo.toml", "anathema-core", "x86_64-pc-windows-msvc"),
    ("Cargo.toml", "anathema-xboot", "x86_64-unknown-uefi"),
    ("Cargo.toml", "anathema-setup", "x86_64-unknown-linux-gnu"),
    ("Cargo.toml", "anathema-setup", "aarch64-apple-darwin"),
    ("Cargo.toml", "anathema-setup", "x86_64-pc-windows-msvc"),
    ("tools/m27/aot/Cargo.toml", "m27aot", "x86_64-unknown-linux-musl"),
    ("tools/m27/aot/Cargo.toml", "m27aot", "x86_64-pc-windows-msvc"),
]
LICENCE_FILE = re.compile(r"^(licen[sc]e|copying|copyright|notice|unlicense)", re.I)

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def crates(manifest, package, target):
    """The registry crates linked into `package`: normal dependencies only, no build tools and no macros. `cargo tree`
    resolves the features this one package asks for; `cargo metadata` alone would add the whole workspace's."""
    path = os.path.join(ROOT, manifest)
    tree = subprocess.check_output(["cargo", "tree", "--locked", "--manifest-path", path, "-p", package, "--target", target,
                                    "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}"], text=True)
    used = {(w[0], w[1].lstrip("v")) for w in (line.split() for line in tree.splitlines()) if len(w) >= 2}
    m = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked",
                                            "--filter-platform", target, "--manifest-path", path]))
    return [p for p in m["packages"] if p["source"] is not None and (p["name"], p["version"]) in used]


def texts(p):
    d = os.path.dirname(p["manifest_path"])
    names = sorted(n for n in os.listdir(d) if LICENCE_FILE.match(n) and os.path.isfile(os.path.join(d, n)))
    # some keep them in a folder
    for sub in ("LICENSES", "LICENCES"):
        if os.path.isdir(os.path.join(d, sub)):
            names += sorted(os.path.join(sub, n) for n in os.listdir(os.path.join(d, sub)) if os.path.isfile(os.path.join(d, sub, n)))
    if p.get("license_file") and os.path.basename(p["license_file"]) not in names:
        names.append(p["license_file"])
    # fonts built into a program come with their own licences, next to them
    if os.path.isdir(os.path.join(d, "fonts")):
        names += sorted(os.path.join("fonts", n) for n in os.listdir(os.path.join(d, "fonts")) if n.endswith(".txt"))
    out = []
    for n in names:
        with open(os.path.join(d, n), encoding="utf-8", errors="replace") as f:
            out.append(f.read().replace("\r\n", "\n").strip("\n"))
    return out


def std():
    """The Rust standard library, which is in every one of these programs: its own licences and the notices of what it
    is built from, out of the toolchain (share/doc/rust)."""
    doc = os.path.join(subprocess.check_output(["rustc", "--print", "sysroot"], cwd=ROOT, text=True).strip(), "share", "doc", "rust")

    def read(*path):
        with open(os.path.join(doc, *path), encoding="utf-8") as f:
            return f.read().replace("\r\n", "\n")

    own = ["Copyright (c) The Rust Project Developers (see https://thanks.rust-lang.org)\nMIT OR Apache-2.0; its Unicode tables "
           "are Copyright (c) 1991-2024 Unicode, Inc., Unicode-3.0."]
    own += [read("licenses", n + ".txt").strip("\n") for n in ("MIT", "Apache-2.0", "Unicode-3.0")]
    deps = {}
    for section in read("COPYRIGHT-library.html").split("<h3>\U0001F4E6 ")[1:]:
        name = section.split("</h3>")[0].strip()
        expr = html.unescape(section.split("<b>License:</b>")[1].split("</p>")[0]).strip()
        texts = [html.unescape(t).strip("\n") for t in re.findall(r"<pre>(.*?)</pre>", section, re.S)]
        deps[name] = (expr, texts)
    if not deps:
        sys.exit("no dependencies found in the toolchain's COPYRIGHT-library.html")
    return own, deps


def main():
    found = {}
    for b in BINARIES:
        for p in crates(*b):
            found[(p["name"], p["version"])] = p
    bodies = {}  # text -> the crates it belongs to
    head, missing, mit = [], [], []
    for (name, version), p in sorted(found.items()):
        expr = p.get("license") or "see the licence text"
        head.append(f"- {name} {version}: {expr}" + (f" ({p['repository']})" if p.get("repository") else ""))
        t = texts(p)
        if not t:
            if "MIT" in expr:
                mit.append(f"{name} {version}: Copyright (c) {', '.join(p.get('authors') or []) or 'its authors'}")
            missing.append(f"{name} {version} ({expr}); authors: {', '.join(p.get('authors') or []) or 'not listed'}")
        for body in t:
            bodies.setdefault(body, []).append(f"{name} {version}")
    own, deps = std()
    for name, (expr, t) in sorted(deps.items()):
        for body in t:
            bodies.setdefault(body, []).append(f"{name} (in the standard library)")
    s = "## Rust crates compiled into Anathema's programs\n\nGenerated by tools/notices/crates.py. Do not edit.\n\n" + "\n".join(head) + "\n"
    if missing:
        s += "\n### Crates that publish no licence file\n\n" + "\n".join("- " + m for m in missing) + "\n"
    if mit:
        s += "\n### Used under the MIT licence, whose text they do not publish\n\n" + "\n".join(mit) + "\n\n" + MIT + "\n"
    s += "\n## The Rust standard library\n\n" + "\n\n".join(own) + "\n\nIt is built from:\n\n"
    s += "".join(f"- {n}: {e}\n" for n, (e, _) in sorted(deps.items()))
    for body, who in sorted(bodies.items(), key=lambda kv: kv[1]):
        s += f"\n### {', '.join(who)}\n\n{body}\n"
    if "--check" in sys.argv:
        with open(OUT, encoding="utf-8") as f:
            if f.read().replace("\r\n", "\n") != s:
                sys.exit("THIRD_PARTY_CRATES.txt is out of date: run tools/notices/crates.py")
        return
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(s)
    print(f"{len(found)} crates, {len(bodies)} texts, {len(missing)} without a licence file")
    for m in missing:
        print("  no file:", m)


main()

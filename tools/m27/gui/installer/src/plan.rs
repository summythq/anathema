//! The drive as it is and as it will be, piece by piece, for the two bars of a plan. Nothing is decided here: the place
//! comes from `offer.rs`, and the pieces of the new system are where `target.rs` puts them (a test there compares them).

use crate::model::*;
use crate::{offer, say};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// never touched, whatever is chosen
    Needed,
    Stays,
    Goes,
    Macos,
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub start: u64,
    pub size: u64,
    pub what: What,
    pub name: String,
}

/// Empty space smaller than this is in every table and says nothing.
const REST: u64 = 16 * MIB;

/// The pieces in the order of the drive, with the space nothing lies in between them.
fn with_empty(d: &Disk, mut used: Vec<Piece>) -> Vec<Piece> {
    used.sort_by_key(|p| p.start);
    let (mut at, mut out) = (0, vec![]);
    let empty = |from: u64, to: u64, out: &mut Vec<Piece>| {
        if to.saturating_sub(from) >= REST {
            out.push(Piece { start: from, size: to - from, what: What::Empty, name: "Empty space".into() });
        }
    };
    for p in used {
        empty(at, p.start, &mut out);
        at = at.max(p.start + p.size);
        out.push(p);
    }
    empty(at, d.size, &mut out);
    out
}

fn piece(p: &Part, what: What) -> Piece {
    Piece { start: p.start, size: p.size, what, name: say::name(p) }
}

/// The drive now, with what goes to make `place` marked. Without a place nothing is.
pub fn now(d: &Disk, place: Option<&Place>, marked: &[u32]) -> Vec<Piece> {
    let goes = |p: &Part| match place {
        Some(Place::Whole) => true,
        Some(Place::Beside(r) | Place::Instead(r)) => r.gone.contains(&p.number),
        None => marked.contains(&p.number),
    };
    with_empty(d, d.parts.iter().map(|p| piece(p, if goes(p) { What::Goes } else if offer::may_delete(p).is_err() { What::Needed } else { What::Stays })).collect())
}

/// The drive when the installation is done.
pub fn after(d: &Disk, place: &Place, layout: &Layout) -> Vec<Piece> {
    let (at, mut used) = match place {
        Place::Whole => (MIB, vec![]),
        Place::Beside(r) | Place::Instead(r) => (r.start, d.kept(r).into_iter().map(|p| piece(p, if offer::may_delete(p).is_err() { What::Needed } else { What::Stays })).collect()),
    };
    used.push(Piece { start: at, size: layout.esp, what: What::Macos, name: "Start-up files for macOS".into() });
    used.push(Piece { start: at + layout.esp, size: layout.macos, what: What::Macos, name: "macOS".into() });
    with_empty(d, used)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(number: u32, start: u64, size: u64, reserved: bool) -> Part {
        Part { number, start, size, kind: "Microsoft basic data".into(), name: String::new(), fs: "NTFS".into(), label: String::new(), reserved, replaceable: true, blank: false, pending: false, windows: false, asleep: false, given_up: false }
    }

    #[test]
    fn the_two_bars_show_what_goes_what_stays_and_where_macos_is() {
        let d = Disk { id: "sda".into(), model: "T".into(), serial: "S".into(), size: 600 * GIB, bus: Bus::Sata, rotational: false, table: "GPT".into(), parts: vec![part(1, MIB, GIB, true), part(3, 300 * GIB, 299 * GIB, false), part(2, 2 * GIB, 200 * GIB, false)], systems: vec![], refusal: None, generation: "1".into(), loader: false, unrecognised: false, table_id: 0, guid: String::new(), usable: None, twin: false, asleep_elsewhere: false, erasing: false };
        let place = Place::Instead(offer::plan(&d, &[2]).unwrap());
        let what = |v: &[Piece]| v.iter().map(|p| p.what).collect::<Vec<_>>();
        use What::*;
        assert_eq!(what(&now(&d, None, &[])), [Needed, Empty, Stays, Empty, Stays, Empty]);
        assert_eq!(what(&now(&d, Some(&place), &[])), [Needed, Empty, Goes, Empty, Stays, Empty]);
        let l = layout_beside(place.region().unwrap().size, Some(MACOS_MIN)).unwrap();
        let a = after(&d, &place, &l);
        assert_eq!(what(&a), [Needed, Macos, Macos, Empty, Stays, Empty]);
        assert_eq!(a[2].size, MACOS_MIN);
        assert_eq!(what(&now(&d, Some(&Place::Whole), &[])), [Goes, Empty, Goes, Empty, Goes, Empty]);
        assert_eq!(what(&after(&d, &Place::Whole, &layout_for(d.size).unwrap())), [Macos, Macos, Empty]);
        // nothing lies over anything else, in either
        for v in [now(&d, None, &[]), a] {
            assert!(v.windows(2).all(|w| w[0].start + w[0].size <= w[1].start));
            assert!(v.iter().all(|p| p.start + p.size <= d.size));
        }
    }
}

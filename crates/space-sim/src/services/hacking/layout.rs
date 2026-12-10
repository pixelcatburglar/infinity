//! Hex board generation for the shared analyzer game.
//! Mirrors hackingUIConst adjacency and uses the server-authored random layout;
//! no database access or alternate game rules live here.

use super::*;

pub(super) fn rand_below(n: usize) -> usize {
    (rand01() * n as f64) as usize % n.max(1)
}

/// Hex neighbours (hackingUIConst.NEIGHBOR_OFFSETS1 on odd rows, ..2 on even rows).
pub(super) fn neighbours((x, y): Coord) -> [Coord; 6] {
    let offsets = if y.rem_euclid(2) == 1 {
        [(0, -1), (1, -1), (-1, 0), (1, 0), (0, 1), (1, 1)]
    } else {
        [(-1, -1), (0, -1), (-1, 0), (1, 0), (-1, 1), (0, 1)]
    };
    offsets.map(|(dx, dy)| (x + dx, y + dy))
}

/// Defense node (subtype, strength, coherence) for a board tier.
pub(super) fn defense(tier: i64) -> (i64, i64, i64) {
    let kinds: &[i64] = if tier >= 2 { &[DS_FIREWALL, DS_ANTIVIRUS, DS_FIREWALL, DS_ANTIVIRUS, DS_SUPPRESSOR, DS_RESTORATION] } else { &[DS_FIREWALL, DS_ANTIVIRUS] };
    match kinds[rand_below(kinds.len())] {
        DS_FIREWALL => (DS_FIREWALL, 8 + 2 * tier, 60 + 10 * tier),
        DS_ANTIVIRUS => (DS_ANTIVIRUS, 15 + 5 * tier, 30 + 5 * tier),
        DS_SUPPRESSOR => (DS_SUPPRESSOR, 10, 40 + 5 * tier),
        _ => (DS_RESTORATION, 8, 50 + 5 * tier),
    }
}

/// A board: (tiles, entry). The entry node starts revealed.
pub(super) fn board(tier: i64, mut next_id: impl FnMut() -> i64) -> (HashMap<Coord, Tile>, Coord) {
    let tier = tier.clamp(1, 4);
    let start: Coord = (1 + rand_below((BOARD - 2) as usize) as i64, BOARD - 1);
    let mut cells = vec![start];
    let mut set = HashSet::from([start]);
    let size = 26 + 4 * tier as usize;
    let mut guard = 0;
    while cells.len() < size && guard < 10_000 {
        guard += 1;
        let from = cells[rand_below(cells.len())];
        let n = neighbours(from)[rand_below(6)];
        if (0..BOARD).contains(&n.0) && (0..BOARD).contains(&n.1) && set.insert(n) {
            cells.push(n);
        }
    }
    // The core goes as far from the entry as the board reaches.
    let mut dist: HashMap<Coord, i64> = HashMap::from([(start, 0)]);
    let mut queue = VecDeque::from([start]);
    while let Some(c) = queue.pop_front() {
        let d = dist[&c];
        for n in neighbours(c) {
            if set.contains(&n) && !dist.contains_key(&n) {
                dist.insert(n, d + 1);
                queue.push_back(n);
            }
        }
    }
    let far = dist.values().copied().max().unwrap_or(0);
    let candidates: Vec<Coord> = dist.iter().filter(|(_, d)| **d == far).map(|(c, _)| *c).collect();
    let core = candidates[rand_below(candidates.len())];
    let mut rest: Vec<Coord> = cells.iter().copied().filter(|c| *c != start && *c != core).collect();
    for i in (1..rest.len()).rev() {
        rest.swap(i, rand_below(i + 1));
    }
    // A guard beside the core, then the rest anywhere.
    if let Some(i) = rest.iter().position(|c| neighbours(core).contains(c)) {
        let c = rest.remove(i);
        rest.insert(0, c);
    }
    let mut tiles = HashMap::new();
    let mut place = |c: Coord, kind: i64, sub: i64, strength: i64, coherence: i64, hidden: bool| {
        tiles.insert(c, Tile { id: next_id(), kind, sub, coord: c, hidden, blocked: false, strength, coherence, max_coherence: coherence });
    };
    place(start, TYPE_SEGMENT, SUBTYPE_NONE, 0, 0, false);
    let core_sub = match tier {
        1 => CORE_LOW,
        2 | 3 => CORE_MEDIUM,
        _ => CORE_HIGH,
    };
    place(core, TYPE_CORE, core_sub, 5 + 5 * tier, 40 + 15 * tier, true);
    let defenses = (2 + tier) as usize;
    let utilities = 2;
    let caches = 1 + (tier / 2) as usize;
    for (i, c) in rest.into_iter().enumerate() {
        if i < defenses {
            let (sub, strength, coherence) = defense(tier);
            place(c, TYPE_DEFENSESOFTWARE, sub, strength, coherence, true);
        } else if i < defenses + utilities {
            place(c, TYPE_UTILITYELEMENTTILE, rand_below(4) as i64, 0, 0, true);
        } else if i < defenses + utilities + caches {
            place(c, TYPE_DATACACHE, SUBTYPE_NONE, 0, 0, true);
        } else {
            place(c, TYPE_SEGMENT, SUBTYPE_NONE, 0, 0, true);
        }
    }
    (tiles, start)
}

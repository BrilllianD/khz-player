//! Pure view models for the library panel: which tracks a view holds and how it
//! shows the ones the search kept. No egui and no caching.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::config::{LibraryView, TrackSort};
use crate::library::{PlayStat, Track, group_key};
use crate::paths::is_below;

/// The most tracks that Recently added, Recently played and Most played hold.
pub const RANKED_MAX: usize = 200;

/// One group in a view tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub children: Vec<Node>,
    pub tracks: Vec<usize>,
}

/// The nodes of a view, plus the tracks a flat view lists directly.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViewTree {
    pub nodes: Vec<Node>,
    pub loose: Vec<usize>,
}

/// The tracks `view` holds before a search, each once, in the order `build` takes them.
pub fn members(
    view: LibraryView,
    lib: &[Track],
    plays: Option<&HashMap<PathBuf, PlayStat>>,
) -> Vec<usize> {
    let played = |t: &Track| plays?.get(&t.path).filter(|s| s.plays > 0);
    let mut found = match view {
        LibraryView::ArtistAlbum
        | LibraryView::AlbumList
        | LibraryView::FolderTree
        | LibraryView::TrackList
        | LibraryView::GenreArtistAlbum => return (0..lib.len()).collect(),
        LibraryView::RecentlyAdded => ranked(lib, |t| t.added_at),
        LibraryView::RecentlyPlayed => ranked(lib, |t| played(t).map(|s| s.last_played)),
        LibraryView::MostPlayed => ranked(lib, |t| played(t).map(|s| (s.plays, s.last_played))),
        LibraryView::NeverPlayed => return ranked(lib, |t| played(t).is_none().then_some(())),
    };
    found.truncate(RANKED_MAX);
    found
}

/// The tracks that have a `key`, the greatest first, equal ones in path order.
fn ranked<K: Ord>(lib: &[Track], key: impl Fn(&Track) -> Option<K>) -> Vec<usize> {
    let mut found: Vec<(Reverse<K>, &Path, usize)> = lib
        .iter()
        .enumerate()
        .filter_map(|(i, t)| Some((Reverse(key(t)?), t.path.as_path(), i)))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, _, i)| i).collect()
}

/// Builds `view` from the search-filtered indices `keep`; every index in
/// `keep` appears exactly once in the result. The views of new and played
/// tracks show `keep` in the given order.
pub fn build(view: LibraryView, lib: &[Track], keep: &[usize], roots: &[PathBuf]) -> ViewTree {
    match view {
        LibraryView::ArtistAlbum => ViewTree {
            nodes: artist_nodes(lib, &tree_order(lib, keep), ""),
            loose: Vec::new(),
        },
        LibraryView::AlbumList => album_list(lib, keep),
        LibraryView::FolderTree => folder_tree(lib, keep, roots),
        LibraryView::TrackList => ViewTree {
            nodes: Vec::new(),
            loose: sort_tracks(lib, keep, TrackSort::Artist, false),
        },
        LibraryView::GenreArtistAlbum => genre_artist_album(lib, keep),
        LibraryView::RecentlyAdded
        | LibraryView::RecentlyPlayed
        | LibraryView::MostPlayed
        | LibraryView::NeverPlayed => ViewTree {
            nodes: Vec::new(),
            loose: keep.to_vec(),
        },
    }
}

/// Sorts the tracks in `keep` by `by`; `desc` reverses the primary key only,
/// `None` values stay last and ties keep ascending tree order.
pub fn sort_tracks(lib: &[Track], keep: &[usize], by: TrackSort, desc: bool) -> Vec<usize> {
    match by {
        TrackSort::Artist => sort_entries(entries(lib, keep, artist_key), desc),
        TrackSort::Title => sort_entries(
            entries(lib, keep, |t| Some(group_key(&t.display_title()))),
            desc,
        ),
        TrackSort::Album => sort_entries(
            entries(lib, keep, |t| Some(group_key(t.group_album()))),
            desc,
        ),
        TrackSort::Duration => sort_entries(entries(lib, keep, |t| t.duration_ms), desc),
        TrackSort::Added => sort_entries(entries(lib, keep, |t| t.added_at), desc),
    }
}

fn child_id(parent: &str, key: &str) -> String {
    format!("{parent}\u{1f}{key}")
}

/// Track list artist column: the track artist, or the grouping artist when blank.
fn artist_key(t: &Track) -> Option<String> {
    let artist = t.artist.as_deref().map(str::trim).filter(|s| !s.is_empty());
    Some(group_key(artist.unwrap_or_else(|| t.group_artist())))
}

/// Sort key of today's Artist > Album tree, one per track.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct TreeKey {
    artist: String,
    album: String,
    disc_no: Option<u32>,
    track_no: Option<u32>,
    path: PathBuf,
}

impl TreeKey {
    fn of(t: &Track) -> Self {
        Self {
            artist: group_key(t.group_artist()),
            album: group_key(t.group_album()),
            disc_no: t.disc_no,
            track_no: t.track_no,
            path: t.path.clone(),
        }
    }
}

/// `keep` in today's tree order: artist, album, disc, track, path.
fn tree_order(lib: &[Track], keep: &[usize]) -> Vec<usize> {
    let keys: Vec<TreeKey> = keep.iter().map(|&i| TreeKey::of(&lib[i])).collect();
    let mut order: Vec<usize> = (0..keep.len()).collect();
    order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
    order.into_iter().map(|n| keep[n]).collect()
}

/// The (artist, album) grouping key of each track in `order`.
fn group_keys(lib: &[Track], order: &[usize]) -> Vec<(String, String)> {
    order
        .iter()
        .map(|&i| {
            (
                group_key(lib[i].group_artist()),
                group_key(lib[i].group_album()),
            )
        })
        .collect()
}

/// Artist > Album nodes for a tree-ordered index list.
fn artist_nodes(lib: &[Track], order: &[usize], parent: &str) -> Vec<Node> {
    let keys = group_keys(lib, order);
    let mut artists: Vec<Node> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut counts: Vec<usize> = Vec::new();
    let mut prev: Option<usize> = None;
    for (n, &i) in order.iter().enumerate() {
        let t = &lib[i];
        let new_artist = prev.is_none_or(|p| keys[p].0 != keys[n].0);
        if new_artist {
            artists.push(Node {
                id: child_id(parent, &keys[n].0),
                label: String::new(),
                children: Vec::new(),
                tracks: Vec::new(),
            });
            names.push(t.group_artist().to_string());
            counts.push(0);
        }
        let last = artists.len() - 1;
        counts[last] += 1;
        if new_artist || prev.is_some_and(|p| keys[p].1 != keys[n].1) {
            let year = t.year.map(|y| format!(" [{y}]")).unwrap_or_default();
            let id = child_id(&artists[last].id, &keys[n].1);
            artists[last].children.push(Node {
                id,
                label: format!("{}{year}", t.group_album()),
                children: Vec::new(),
                tracks: Vec::new(),
            });
        }
        artists[last]
            .children
            .last_mut()
            .expect("album")
            .tracks
            .push(i);
        prev = Some(n);
    }
    for ((artist, name), count) in artists.iter_mut().zip(names).zip(counts) {
        artist.label = format!("{name}  ({count})");
    }
    artists
}

/// Flat album list: one node per (artist, album) run in tree order.
fn album_list(lib: &[Track], keep: &[usize]) -> ViewTree {
    let order = tree_order(lib, keep);
    let keys = group_keys(lib, &order);
    let mut nodes: Vec<Node> = Vec::new();
    let mut prev: Option<usize> = None;
    for (n, &i) in order.iter().enumerate() {
        let t = &lib[i];
        if prev.is_none_or(|p| keys[p] != keys[n]) {
            let year = t.year.map(|y| format!(" [{y}]")).unwrap_or_default();
            let id = child_id("", &format!("{}\u{1f}{}", keys[n].0, keys[n].1));
            nodes.push(Node {
                id,
                label: format!("{} - {}{year}", t.group_artist(), t.group_album()),
                children: Vec::new(),
                tracks: Vec::new(),
            });
        }
        nodes.last_mut().expect("album").tracks.push(i);
        prev = Some(n);
    }
    ViewTree {
        nodes,
        loose: Vec::new(),
    }
}

/// Genre > Artist > Album, grouped by the raw genre tag; untagged and blank
/// genres share a last "(no genre)" node.
fn genre_artist_album(lib: &[Track], keep: &[usize]) -> ViewTree {
    let order = tree_order(lib, keep);
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for i in order {
        let key = lib[i].genre.as_deref().map(group_key).unwrap_or_default();
        groups.entry(key).or_default().push(i);
    }
    let mut groups: Vec<(String, Vec<usize>)> = groups.into_iter().collect();
    groups.sort_by(|a, b| (a.0.is_empty(), &a.0).cmp(&(b.0.is_empty(), &b.0)));
    let nodes = groups
        .into_iter()
        .map(|(key, group)| {
            let first = group.first().copied().expect("genre group is not empty");
            let name = lib[first]
                .genre
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("(no genre)");
            let id = child_id("", &key);
            Node {
                children: artist_nodes(lib, &group, &id),
                id,
                label: format!("{name}  ({})", group.len()),
                tracks: Vec::new(),
            }
        })
        .collect();
    ViewTree {
        nodes,
        loose: Vec::new(),
    }
}

/// One directory level of the folder tree, keyed by raw component name.
#[derive(Default)]
struct Dir {
    tracks: Vec<usize>,
    children: BTreeMap<String, Dir>,
}

/// Folder tree: each track under the deepest matching root, tracks outside
/// every root under a last "Other" node.
fn folder_tree(lib: &[Track], keep: &[usize], roots: &[PathBuf]) -> ViewTree {
    let mut dirs: Vec<Dir> = roots.iter().map(|_| Dir::default()).collect();
    let mut other: Vec<usize> = Vec::new();
    for &i in keep {
        let path = &lib[i].path;
        match best_root(path, roots) {
            Some(ri) => {
                let rel = path.strip_prefix(&roots[ri]).unwrap_or(path);
                insert_track(&mut dirs[ri], rel, i);
            }
            None => other.push(i),
        }
    }
    let mut nodes: Vec<Node> = Vec::new();
    for (ri, dir) in dirs.iter().enumerate() {
        if dir.tracks.is_empty() && dir.children.is_empty() {
            continue;
        }
        let label = roots[ri].display().to_string();
        let id = child_id("", &roots[ri].to_string_lossy());
        nodes.push(dir_node(lib, id, label, dir));
    }
    if !other.is_empty() {
        nodes.push(other_node(lib, other));
    }
    ViewTree {
        nodes,
        loose: Vec::new(),
    }
}

/// The deepest root that `path` lies under, first in `roots` order on a tie.
fn best_root(path: &Path, roots: &[PathBuf]) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for (ri, root) in roots.iter().enumerate() {
        if !is_below(path, root) {
            continue;
        }
        let depth = root.components().count();
        if best.is_none_or(|(_, d)| depth > d) {
            best = Some((ri, depth));
        }
    }
    best.map(|(ri, _)| ri)
}

/// Puts `index` into the directory chain of `rel` below `root`; a file directly
/// in the root stays in the root's own `tracks`.
fn insert_track(root: &mut Dir, rel: &Path, index: usize) {
    let mut dir = root;
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            let name = comp.as_os_str().to_string_lossy().into_owned();
            dir = dir.children.entry(name).or_default();
        }
    }
    dir.tracks.push(index);
}

fn dir_node(lib: &[Track], id: String, label: String, dir: &Dir) -> Node {
    let mut children: Vec<Node> = dir
        .children
        .iter()
        .map(|(name, sub)| dir_node(lib, child_id(&id, name), name.clone(), sub))
        .collect();
    children.sort_by(|a, b| {
        group_key(&a.label)
            .cmp(&group_key(&b.label))
            .then_with(|| a.label.cmp(&b.label))
    });
    let mut tracks = dir.tracks.clone();
    sort_folder_tracks(lib, &mut tracks);
    Node {
        id,
        label,
        children,
        tracks,
    }
}

/// Tracks under a node, ordered by (folded file name, path).
fn sort_folder_tracks(lib: &[Track], tracks: &mut Vec<usize>) {
    let mut entries: Vec<((String, PathBuf), usize)> = tracks
        .iter()
        .map(|&i| {
            let name = lib[i]
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            ((group_key(&name), lib[i].path.clone()), i)
        })
        .collect();
    entries.sort_by_cached_key(|(key, _)| key.clone());
    *tracks = entries.into_iter().map(|(_, i)| i).collect();
}

/// "Other" node for tracks outside every root, one child per parent directory.
fn other_node(lib: &[Track], tracks: Vec<usize>) -> Node {
    let mut by_parent: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for i in tracks {
        let parent = lib[i]
            .path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        by_parent.entry(parent).or_default().push(i);
    }
    let children = by_parent
        .into_iter()
        .map(|(parent, mut tracks)| {
            sort_folder_tracks(lib, &mut tracks);
            Node {
                id: child_id("\u{1f}", &parent),
                label: parent,
                children: Vec::new(),
                tracks,
            }
        })
        .collect();
    Node {
        id: "\u{1f}".to_string(),
        label: "Other".to_string(),
        children,
        tracks: Vec::new(),
    }
}

fn entries<V: Ord>(
    lib: &[Track],
    keep: &[usize],
    primary: impl Fn(&Track) -> Option<V>,
) -> Vec<(Option<V>, TreeKey, usize)> {
    keep.iter()
        .map(|&i| (primary(&lib[i]), TreeKey::of(&lib[i]), i))
        .collect()
}

/// Sorts one precomputed key per index: primary descending only between two
/// `Some`s, `None` last in both directions, ties by ascending tree key.
fn sort_entries<V: Ord>(mut entries: Vec<(Option<V>, TreeKey, usize)>, desc: bool) -> Vec<usize> {
    entries.sort_by(|a, b| {
        let primary = match (&a.0, &b.0) {
            (Some(x), Some(y)) => {
                if desc {
                    y.cmp(x)
                } else {
                    x.cmp(y)
                }
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        primary.then_with(|| a.1.cmp(&b.1))
    });
    entries.into_iter().map(|(_, _, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(
        path: &str,
        artist: Option<&str>,
        album_artist: Option<&str>,
        album: Option<&str>,
        genre: Option<&str>,
        year: Option<u32>,
        track_no: Option<u32>,
    ) -> Track {
        Track {
            path: PathBuf::from(path),
            artist: artist.map(str::to_owned),
            album_artist: album_artist.map(str::to_owned),
            album: album.map(str::to_owned),
            genre: genre.map(str::to_owned),
            year,
            track_no,
            ..Default::default()
        }
    }

    fn all(lib: &[Track]) -> Vec<usize> {
        (0..lib.len()).collect()
    }

    fn collect_tracks(node: &Node, out: &mut Vec<usize>) {
        out.extend(node.tracks.iter().copied());
        for child in &node.children {
            collect_tracks(child, out);
        }
    }

    fn collect_ids(node: &Node, out: &mut Vec<String>) {
        out.push(node.id.clone());
        for child in &node.children {
            collect_ids(child, out);
        }
    }

    /// Every track index a tree places: `loose` plus every node's `tracks`,
    /// recursively through `children`.
    fn placed(tree: &ViewTree) -> Vec<usize> {
        let mut out = tree.loose.clone();
        for node in &tree.nodes {
            collect_tracks(node, &mut out);
        }
        out
    }

    fn mixed() -> (Vec<Track>, Vec<PathBuf>) {
        let mut lib = vec![
            t(
                "/m/Alpha/A1/1.mp3",
                Some("Alpha"),
                None,
                Some("A1"),
                Some("Rock"),
                Some(2000),
                Some(1),
            ),
            t(
                "/m/Alpha/a1/2.mp3",
                Some("Alpha"),
                Some("Alpha"),
                Some("a1"),
                Some("rock"),
                None,
                Some(2),
            ),
            t(
                "/m/beta/B1/1.mp3",
                Some("beta"),
                None,
                Some("B1"),
                Some("Pop"),
                None,
                Some(1),
            ),
            t(
                "/m/sub/z.mp3",
                Some("Кино"),
                Some("Кино"),
                Some("Звезда"),
                None,
                Some(1990),
                Some(1),
            ),
            t(
                "/m/kino/y.mp3",
                Some("КИНО"),
                None,
                Some("ЗВЕЗДА"),
                Some("  "),
                None,
                Some(2),
            ),
            t(
                "/m/Rock/1.mp3",
                None,
                None,
                None,
                Some("rock"),
                None,
                Some(1),
            ),
            t("/m/x.mp3", None, None, None, None, None, None),
            t(
                "/m/rock/2.mp3",
                None,
                None,
                Some("Unknown Album"),
                Some(" "),
                None,
                None,
            ),
            t(
                "/elsewhere/d/w.mp3",
                Some("Delta"),
                None,
                Some("D1"),
                None,
                None,
                None,
            ),
            t("/mx/q.mp3", None, None, None, None, None, None),
        ];
        lib[0].duration_ms = Some(2000);
        lib[0].added_at = Some(100);
        lib[2].added_at = Some(300);
        lib[3].added_at = Some(400);
        lib[5].added_at = Some(500);
        lib[8].added_at = Some(600);
        lib[9].added_at = Some(700);
        (lib, vec![PathBuf::from("/m"), PathBuf::from("/m/sub")])
    }

    #[test]
    fn artist_album_labels_and_order() {
        let lib = vec![
            t(
                "/m/alpha/2.mp3",
                Some("Alpha"),
                None,
                Some("A1"),
                None,
                Some(2000),
                Some(2),
            ),
            t(
                "/m/alpha/1.mp3",
                Some("Alpha"),
                None,
                Some("A1"),
                None,
                Some(2000),
                Some(1),
            ),
            t(
                "/m/beta/1.mp3",
                Some("beta"),
                None,
                Some("B1"),
                None,
                Some(1999),
                Some(1),
            ),
            t(
                "/m/kino/1.mp3",
                Some("Кино"),
                None,
                Some("Звезда"),
                None,
                Some(2000),
                Some(1),
            ),
            t(
                "/m/kino2/2.mp3",
                Some("КИНО"),
                None,
                Some("ЗВЕЗДА"),
                None,
                Some(2000),
                Some(2),
            ),
            t(
                "/m/kino3/1.mp3",
                Some("кино"),
                None,
                Some("Другой"),
                None,
                Some(2000),
                Some(1),
            ),
        ];
        let view = build(LibraryView::ArtistAlbum, &lib, &all(&lib), &[]);
        let labels: Vec<&str> = view.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(labels, ["Alpha  (2)", "beta  (1)", "кино  (3)"]);
        assert_eq!(view.nodes[0].children[0].label, "A1 [2000]");
        assert_eq!(view.nodes[0].children[0].tracks, [1, 0]);
        assert!(view.loose.is_empty());

        // Cyrillic case variants group into one artist with two albums, as in
        // `groups_case_variants_of_cyrillic_names` of the panel.
        let kino = &view.nodes[2];
        assert_eq!(kino.children.len(), 2);
        assert_eq!(kino.children[0].label, "Другой [2000]");
        assert_eq!(kino.children[0].tracks, [5]);
        assert_eq!(kino.children[1].label, "Звезда [2000]");
        assert_eq!(kino.children[1].tracks, [3, 4]);
    }

    #[test]
    fn album_artist_preferred_and_untagged_go_to_unknown() {
        let lib = vec![
            t(
                "/m/x/1.mp3",
                Some("Artist"),
                Some("Album Artist"),
                Some("Alb"),
                None,
                Some(2000),
                Some(1),
            ),
            t(
                "/m/y/2.mp3",
                Some("Track Artist"),
                None,
                Some("Alb2"),
                None,
                Some(2001),
                Some(1),
            ),
            t("/m/z/3.mp3", None, None, None, None, None, None),
            t(
                "/m/x/4.mp3",
                Some("Guest"),
                Some("Album Artist"),
                Some("Alb"),
                None,
                Some(2000),
                Some(2),
            ),
        ];
        let view = build(LibraryView::ArtistAlbum, &lib, &all(&lib), &[]);
        let labels: Vec<&str> = view.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Album Artist  (2)",
                "Track Artist  (1)",
                "Unknown Artist  (1)"
            ]
        );
        assert_eq!(view.nodes[0].children.len(), 1);
        assert_eq!(view.nodes[0].children[0].tracks, [0, 3]);
        let unknown = &view.nodes[2];
        assert_eq!(unknown.children.len(), 1);
        assert_eq!(unknown.children[0].label, "Unknown Album");
        assert_eq!(unknown.children[0].tracks, [2]);
    }

    #[test]
    fn album_list_labels() {
        let lib = vec![
            t(
                "/m/a/1.mp3",
                Some("Alpha"),
                None,
                Some("A1"),
                None,
                Some(2000),
                Some(1),
            ),
            t(
                "/m/a/2.mp3",
                Some("Alpha"),
                None,
                Some("A1"),
                None,
                Some(2000),
                Some(2),
            ),
            t(
                "/m/b/1.mp3",
                Some("Beta"),
                None,
                Some("B2"),
                None,
                Some(2001),
                Some(1),
            ),
        ];
        let keep = all(&lib);
        let tree = build(LibraryView::ArtistAlbum, &lib, &keep, &[]);
        let list = build(LibraryView::AlbumList, &lib, &keep, &[]);
        let labels: Vec<&str> = list.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(labels, ["Alpha - A1 [2000]", "Beta - B2 [2001]"]);
        assert_eq!(list.nodes[0].tracks, [0, 1]);
        assert!(list.nodes[0].children.is_empty());
        assert_eq!(list.nodes[0].id, tree.nodes[0].children[0].id);
    }

    #[test]
    fn genre_raw_string_and_no_genre_last() {
        let lib = vec![
            t(
                "/m/0.mp3",
                Some("A"),
                None,
                Some("Alb0"),
                Some("Rock; Pop"),
                None,
                Some(1),
            ),
            t(
                "/m/1.mp3",
                Some("B"),
                None,
                Some("Alb1"),
                Some("rock"),
                None,
                Some(1),
            ),
            t(
                "/m/2.mp3",
                Some("C"),
                None,
                Some("Alb2"),
                Some("Rock "),
                None,
                Some(1),
            ),
            t(
                "/m/3.mp3",
                Some("D"),
                None,
                Some("Alb3"),
                None,
                None,
                Some(1),
            ),
            t(
                "/m/4.mp3",
                Some("E"),
                None,
                Some("Alb4"),
                Some("  "),
                None,
                Some(1),
            ),
        ];
        let view = build(LibraryView::GenreArtistAlbum, &lib, &all(&lib), &[]);
        let labels: Vec<&str> = view.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(labels, ["rock  (2)", "Rock; Pop  (1)", "(no genre)  (2)"]);
        assert_eq!(view.nodes[0].children.len(), 2);
        assert_eq!(view.nodes[1].children[0].label, "A  (1)");
        assert_eq!(view.nodes[2].children.len(), 2);
        assert!(view.loose.is_empty());
    }

    #[test]
    fn folder_tree_nesting_root_tracks_and_other() {
        let lib = vec![
            t("/m/x.mp3", None, None, None, None, None, None),
            t("/m/a/b/y.mp3", None, None, None, None, None, None),
            t("/m/sub/z.mp3", None, None, None, None, None, None),
            t("/elsewhere/d/w.mp3", None, None, None, None, None, None),
            t("/m/Rock/1.mp3", None, None, None, None, None, None),
            t("/m/rock/2.mp3", None, None, None, None, None, None),
            t("/mx/q.mp3", None, None, None, None, None, None),
        ];
        let roots = vec![PathBuf::from("/m"), PathBuf::from("/m/sub")];
        let view = build(LibraryView::FolderTree, &lib, &all(&lib), &roots);
        assert_eq!(view.nodes.len(), 3);

        let m = &view.nodes[0];
        assert_eq!(m.label, "/m");
        assert_eq!(m.tracks, [0]);
        let names: Vec<&str> = m.children.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(names, ["a", "Rock", "rock"]);
        assert_eq!(m.children[0].children[0].label, "b");
        assert_eq!(m.children[0].children[0].tracks, [1]);
        assert_ne!(m.children[1].id, m.children[2].id);
        assert_eq!(m.children[1].tracks, [4]);
        assert_eq!(m.children[2].tracks, [5]);
        let mut m_tracks = Vec::new();
        collect_tracks(m, &mut m_tracks);
        assert!(!m_tracks.contains(&6));

        let sub = &view.nodes[1];
        assert_eq!(sub.label, "/m/sub");
        assert_eq!(sub.tracks, [2]);
        assert!(sub.children.is_empty());

        let other = &view.nodes[2];
        assert_eq!(other.label, "Other");
        assert_eq!(other.id, "\u{1f}");
        let parents: Vec<&str> = other.children.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(parents, ["/elsewhere/d", "/mx"]);
        assert_eq!(other.children[0].tracks, [3]);
        assert_eq!(other.children[1].tracks, [6]);
        assert!(view.loose.is_empty());
    }

    #[test]
    fn a_path_that_leaves_its_folder_is_under_other() {
        let lib = vec![
            t("/m/x.mp3", None, None, None, None, None, None),
            t("/m/a/../b/y.mp3", None, None, None, None, None, None),
        ];
        let roots = vec![PathBuf::from("/m")];
        let view = build(LibraryView::FolderTree, &lib, &all(&lib), &roots);
        assert_eq!(view.nodes.len(), 2);
        assert_eq!(view.nodes[0].label, "/m");
        assert_eq!(view.nodes[0].tracks, [0]);
        let other = &view.nodes[1];
        assert_eq!(other.label, "Other");
        assert_eq!(other.children.len(), 1);
        assert_eq!(other.children[0].label, "/m/a/../b");
        assert_eq!(other.children[0].tracks, [1]);
        assert!(view.loose.is_empty());
    }

    #[test]
    fn track_list_is_loose_only() {
        let lib = vec![
            t(
                "/m/b/1.mp3",
                Some("Beta"),
                None,
                Some("B1"),
                None,
                None,
                Some(1),
            ),
            t(
                "/m/a/1.mp3",
                Some("Alpha"),
                None,
                Some("A1"),
                None,
                None,
                Some(1),
            ),
            t(
                "/m/c/1.mp3",
                Some("Gamma"),
                None,
                Some("C1"),
                None,
                None,
                Some(1),
            ),
        ];
        let keep = vec![2, 0];
        let view = build(LibraryView::TrackList, &lib, &keep, &[]);
        assert!(view.nodes.is_empty());
        assert_eq!(
            view.loose,
            sort_tracks(&lib, &keep, TrackSort::Artist, false)
        );
        assert_eq!(view.loose, [0, 2]);
    }

    #[test]
    fn sort_tracks_each_column_both_ways() {
        let mut lib = vec![
            t(
                "/m/a/1.mp3",
                Some("Alpha"),
                None,
                Some("A1"),
                None,
                None,
                Some(1),
            ),
            t(
                "/m/b/2.mp3",
                Some("beta"),
                None,
                Some("B1"),
                None,
                None,
                Some(1),
            ),
            t(
                "/m/c/3.mp3",
                Some("Gamma"),
                None,
                Some("C1"),
                None,
                None,
                Some(1),
            ),
            t(
                "/m/d/4.mp3",
                Some("delta"),
                None,
                Some("D1"),
                None,
                None,
                Some(1),
            ),
        ];
        lib[0].duration_ms = Some(3000);
        lib[0].added_at = Some(100);
        lib[1].duration_ms = Some(1000);
        lib[2].duration_ms = Some(3000);
        lib[2].added_at = Some(300);
        lib[3].added_at = Some(200);

        let keep = vec![3, 0, 2, 1];
        let cases: [(TrackSort, [usize; 4], [usize; 4]); 5] = [
            (TrackSort::Artist, [0, 1, 3, 2], [2, 3, 1, 0]),
            (TrackSort::Title, [0, 1, 2, 3], [3, 2, 1, 0]),
            (TrackSort::Album, [0, 1, 2, 3], [3, 2, 1, 0]),
            (TrackSort::Duration, [1, 0, 2, 3], [0, 2, 1, 3]),
            (TrackSort::Added, [0, 3, 2, 1], [2, 3, 0, 1]),
        ];
        for (by, asc, desc) in cases {
            assert_eq!(sort_tracks(&lib, &keep, by, false), asc, "{by:?} asc");
            assert_eq!(sort_tracks(&lib, &keep, by, true), desc, "{by:?} desc");
        }
    }

    #[test]
    fn ids_unique_per_view() {
        let (lib, roots) = mixed();
        let keep = all(&lib);
        for view in LibraryView::ALL {
            let tree = build(view, &lib, &keep, &roots);
            let mut got: Vec<String> = Vec::new();
            for node in &tree.nodes {
                collect_ids(node, &mut got);
            }
            let count = got.len();
            got.sort();
            got.dedup();
            assert_eq!(got.len(), count, "{view:?}");
        }
    }

    #[test]
    fn every_view_places_each_kept_track_exactly_once() {
        let (lib, roots) = mixed();
        let keeps = [all(&lib), vec![8, 0, 5, 3, 7, 2], Vec::new()];
        for keep in keeps {
            let mut expected = keep.clone();
            expected.sort();
            for view in LibraryView::ALL {
                let tree = build(view, &lib, &keep, &roots);
                let mut got = placed(&tree);
                got.sort();
                let count = got.len();
                got.dedup();
                assert_eq!(
                    got.len(),
                    count,
                    "{view:?} places a track twice for keep {keep:?}"
                );
                assert_eq!(
                    got, expected,
                    "{view:?} loses or invents tracks for keep {keep:?}"
                );
            }
            for by in TrackSort::ALL {
                for desc in [false, true] {
                    let mut got = sort_tracks(&lib, &keep, by, desc);
                    got.sort();
                    assert_eq!(
                        got, expected,
                        "{by:?} with desc={desc} loses or invents tracks for keep {keep:?}"
                    );
                }
            }
        }
    }

    /// A track at `path`, added at `added_at`.
    fn added(path: &str, added_at: Option<i64>) -> Track {
        Track {
            added_at,
            ..Track::from_path(path.into())
        }
    }

    fn stats(of: &[(&str, u32, i64)]) -> HashMap<PathBuf, PlayStat> {
        of.iter()
            .map(|&(path, plays, last_played)| {
                (PathBuf::from(path), PlayStat { plays, last_played })
            })
            .collect()
    }

    #[test]
    fn members_of_each_view_are_ranked_with_ties_in_path_order() {
        // Library order, path order and each rank order differ.
        let lib = vec![
            added("/m/e.mp3", Some(10)),
            added("/m/c.mp3", Some(30)),
            added("/m/f.mp3", None),
            added("/m/a.mp3", Some(10)),
            added("/m/d.mp3", Some(20)),
            added("/m/b.mp3", Some(30)),
            added("/m/g.mp3", None),
        ];
        let plays = stats(&[
            ("/m/e.mp3", 2, 500),
            ("/m/c.mp3", 5, 100),
            ("/m/f.mp3", 2, 900),
            ("/m/a.mp3", 2, 500),
            ("/m/d.mp3", 0, 999),
            ("/elsewhere/x.mp3", 9, 999),
        ]);
        let of = |view| members(view, &lib, Some(&plays));
        assert_eq!(of(LibraryView::RecentlyAdded), [5, 1, 4, 3, 0]);
        assert_eq!(of(LibraryView::RecentlyPlayed), [2, 3, 0, 1]);
        assert_eq!(of(LibraryView::MostPlayed), [1, 2, 3, 0]);
        // An entry with no play counts as never played.
        assert_eq!(of(LibraryView::NeverPlayed), [5, 4, 6]);
        for view in &LibraryView::ALL[..5] {
            assert_eq!(of(*view), all(&lib), "{view:?}");
        }
    }

    #[test]
    fn members_without_statistics_or_library() {
        let lib = vec![added("/m/b.mp3", None), added("/m/a.mp3", None)];
        let outside = stats(&[("/elsewhere/x.mp3", 3, 100)]);
        for plays in [None, Some(&outside)] {
            for view in [LibraryView::RecentlyPlayed, LibraryView::MostPlayed] {
                assert!(members(view, &lib, plays).is_empty(), "{view:?}");
            }
            assert_eq!(members(LibraryView::NeverPlayed, &lib, plays), [1, 0]);
        }
        assert!(members(LibraryView::RecentlyAdded, &lib, None).is_empty());
        for view in LibraryView::ALL {
            assert!(members(view, &[], Some(&outside)).is_empty(), "{view:?}");
        }
    }

    #[test]
    fn members_are_limited_except_never_played() {
        for n in [199, 200, 201] {
            let lib: Vec<Track> = (0..n)
                .map(|i| added(&format!("/m/{i:03}.mp3"), Some(i)))
                .collect();
            let plays: HashMap<PathBuf, PlayStat> = lib
                .iter()
                .zip(1..)
                .map(|(t, k)| {
                    let stat = PlayStat {
                        plays: k,
                        last_played: i64::from(k),
                    };
                    (t.path.clone(), stat)
                })
                .collect();
            let newest_first: Vec<usize> = (0..lib.len()).rev().take(RANKED_MAX).collect();
            for view in [
                LibraryView::RecentlyAdded,
                LibraryView::RecentlyPlayed,
                LibraryView::MostPlayed,
            ] {
                let got = members(view, &lib, Some(&plays));
                assert_eq!(got, newest_first, "{view:?} of {n}");
            }
            let never = members(LibraryView::NeverPlayed, &lib, None);
            assert_eq!(never, all(&lib), "{n}");
        }
    }
}

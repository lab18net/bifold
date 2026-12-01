//! Shortcuts for the "Go to" dialog: Home, every mounted volume, and the
//! user's own folders (`[shortcuts]` in the config), plus the scrolling list
//! model both front ends draw.

use std::collections::BTreeMap;
use std::fs;
use std::ops::Range;
use std::path::Path;

use crate::fsops;

/// Rows shown at once; a longer list scrolls.
pub const VISIBLE: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    Volume,
    /// From `[shortcuts]`; the only kind that can be removed.
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub label: String,
    /// As written; may start with `~`. Use [`Place::resolved`] to open it.
    pub path: String,
    pub kind: PlaceKind,
}

impl Place {
    pub fn resolved(&self) -> std::path::PathBuf {
        fsops::expand_home(&self.path)
    }
}

/// Home, then the volumes, then the custom shortcuts (by label).
pub fn all(volumes: Vec<Place>, custom: &BTreeMap<String, String>) -> Vec<Place> {
    let mut places = Vec::new();
    if fsops::home_dir().is_some() {
        places.push(Place {
            label: "Home".into(),
            path: "~".into(),
            kind: PlaceKind::Home,
        });
    }
    places.extend(volumes);
    places.extend(custom.iter().map(|(label, path)| Place {
        label: label.clone(),
        path: path.clone(),
        kind: PlaceKind::Custom,
    }));
    places
}

/// The mounted volumes of this machine.
pub fn volumes() -> Vec<Place> {
    if cfg!(target_os = "macos") {
        volumes_in(Path::new("/Volumes"))
    } else if let Ok(text) = fs::read_to_string("/proc/mounts") {
        parse_mounts(&text)
    } else {
        Vec::new()
    }
}

/// macOS style: every entry of `dir` (usually `/Volumes`) that is a folder, or a
/// link to one (the boot volume is a link to `/`).
pub fn volumes_in(dir: &Path) -> Vec<Place> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<Place> = read
        .flatten()
        .filter(|entry| fs::metadata(entry.path()).is_ok_and(|m| m.is_dir()))
        .filter_map(|entry| {
            let label = entry.file_name().to_string_lossy().into_owned();
            // Dotfiles and macOS's own plumbing (Time Machine snapshots) are not volumes.
            (!label.starts_with('.') && !label.starts_with("com.apple.")).then(|| Place {
                label,
                path: entry.path().display().to_string(),
                kind: PlaceKind::Volume,
            })
        })
        .collect();
    found.sort_by_key(|p| p.label.to_lowercase());
    found
}

/// Linux style: `/proc/mounts` lines `device mountpoint fstype …`. Real block
/// devices and network file systems count; pseudo file systems, loop devices
/// (snaps) and the boot partitions do not.
pub fn parse_mounts(text: &str) -> Vec<Place> {
    const NETWORK: [&str; 6] = ["nfs", "nfs4", "cifs", "smbfs", "fuse.sshfs", "9p"];
    let mut found: Vec<Place> = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(device), Some(mount), Some(fstype)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let block = device.starts_with("/dev/") && !device.starts_with("/dev/loop");
        if !(block || NETWORK.contains(&fstype)) {
            continue;
        }
        let mount = unescape_mount(mount);
        if mount == "/boot" || mount.starts_with("/boot/") || mount.starts_with("/snap/") {
            continue;
        }
        if found.iter().any(|p| p.path == mount) {
            continue; // the same volume mounted twice (bind mounts)
        }
        let label = if mount == "/" {
            "Root".to_string()
        } else {
            Path::new(&mount)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| mount.clone())
        };
        found.push(Place {
            label,
            path: mount,
            kind: PlaceKind::Volume,
        });
    }
    found.sort_by_key(|p| p.label.to_lowercase());
    found
}

/// `/proc/mounts` writes a space as `\040`, a tab as `\011`, a newline as `\012`.
fn unescape_mount(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// A label for a new shortcut to `path`: its folder name, or `Root`.
pub fn label_for(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Root".to_string())
}

/// `path` with the home folder written as `~`.
pub fn collapse_home(path: &Path) -> String {
    if let Some(home) = fsops::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

/// The list the dialog shows: a selection and a scroll position over `items`.
/// No selection means "the dialog's own text field is in charge".
#[derive(Debug, Clone, Default)]
pub struct PlaceList {
    items: Vec<Place>,
    selected: Option<usize>,
    top: usize,
}

impl PlaceList {
    pub fn new(items: Vec<Place>) -> Self {
        Self {
            items,
            selected: None,
            top: 0,
        }
    }

    pub fn items(&self) -> &[Place] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_place(&self) -> Option<&Place> {
        self.selected.and_then(|i| self.items.get(i))
    }

    pub fn select(&mut self, index: usize) -> Option<&Place> {
        if index < self.items.len() {
            self.selected = Some(index);
        }
        self.selected_place()
    }

    /// Down: the next place (the first when nothing is selected); stops at the end.
    pub fn down(&mut self) -> Option<&Place> {
        if self.items.is_empty() {
            return None;
        }
        let at = self
            .selected
            .map_or(0, |i| (i + 1).min(self.items.len() - 1));
        self.selected = Some(at);
        self.selected_place()
    }

    /// Up: the previous place (the last when nothing is selected); stops at the start.
    pub fn up(&mut self) -> Option<&Place> {
        if self.items.is_empty() {
            return None;
        }
        let at = self
            .selected
            .map_or(self.items.len() - 1, |i| i.saturating_sub(1));
        self.selected = Some(at);
        self.selected_place()
    }

    /// The text was edited by hand: nothing is selected any more.
    pub fn clear_selection(&mut self) {
        self.selected = None;
    }

    /// Drop the selected place if it is a custom shortcut; returns it.
    pub fn remove_selected_custom(&mut self) -> Option<Place> {
        let at = self.selected?;
        if self.items.get(at)?.kind != PlaceKind::Custom {
            return None;
        }
        let removed = self.items.remove(at);
        self.selected = if self.items.is_empty() {
            None
        } else {
            Some(at.min(self.items.len() - 1))
        };
        Some(removed)
    }

    /// Add (or replace by label) a custom shortcut and select it.
    pub fn add_custom(&mut self, place: Place) {
        self.items
            .retain(|p| !(p.kind == PlaceKind::Custom && p.label == place.label));
        let at = self
            .items
            .iter()
            .position(|p| p.kind == PlaceKind::Custom && p.label.as_str() > place.label.as_str())
            .unwrap_or(self.items.len());
        self.items.insert(at, place);
        self.selected = Some(at);
    }

    /// The rows to draw for a window `rows` tall, scrolled just enough to keep
    /// the selection in view. Pure, so drawing can use it; call [`PlaceList::window`]
    /// after moving the selection to make the scroll position stick.
    pub fn view(&self, rows: usize) -> Range<usize> {
        let top = self.top_for(rows.max(1));
        top..(top + rows.max(1)).min(self.items.len())
    }

    /// [`PlaceList::view`], remembering the scroll position.
    pub fn window(&mut self, rows: usize) -> Range<usize> {
        self.top = self.top_for(rows.max(1));
        self.view(rows)
    }

    fn top_for(&self, rows: usize) -> usize {
        let mut top = self.top;
        if let Some(sel) = self.selected {
            if sel < top {
                top = sel;
            } else if sel >= top + rows {
                top = sel + 1 - rows;
            }
        }
        top.min(self.items.len().saturating_sub(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(label: &str, kind: PlaceKind) -> Place {
        Place {
            label: label.into(),
            path: format!("/{label}"),
            kind,
        }
    }

    fn list(n: usize) -> PlaceList {
        PlaceList::new(
            (0..n)
                .map(|i| place(&format!("p{i}"), PlaceKind::Volume))
                .collect(),
        )
    }

    #[test]
    fn home_comes_first_then_volumes_then_custom_by_label() {
        let mut custom = BTreeMap::new();
        custom.insert("zeta".to_string(), "~/z".to_string());
        custom.insert("alpha".to_string(), "~/a".to_string());
        let places = all(vec![place("Disk", PlaceKind::Volume)], &custom);
        let labels: Vec<_> = places.iter().map(|p| p.label.as_str()).collect();
        if fsops::home_dir().is_some() {
            assert_eq!(labels, ["Home", "Disk", "alpha", "zeta"]);
        } else {
            assert_eq!(labels, ["Disk", "alpha", "zeta"]);
        }
        assert_eq!(places.last().unwrap().kind, PlaceKind::Custom);
    }

    #[test]
    fn volumes_in_lists_folders_and_links_to_folders_but_not_files_or_dotfiles() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Backup")).unwrap();
        fs::create_dir(dir.path().join("archive")).unwrap();
        fs::create_dir(dir.path().join(".hidden")).unwrap();
        fs::create_dir(dir.path().join("com.apple.TimeMachine.localsnapshots")).unwrap();
        fs::write(dir.path().join("note.txt"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/", dir.path().join("Macintosh HD")).unwrap();
        let found = volumes_in(dir.path());
        let labels: Vec<_> = found.iter().map(|p| p.label.as_str()).collect();
        #[cfg(unix)]
        assert_eq!(labels, ["archive", "Backup", "Macintosh HD"]);
        #[cfg(not(unix))]
        assert_eq!(labels, ["archive", "Backup"]);
        assert!(found.iter().all(|p| p.kind == PlaceKind::Volume));
        assert!(volumes_in(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn proc_mounts_keeps_real_volumes_and_drops_pseudo_ones() {
        let text = "\
proc /proc proc rw 0 0
/dev/nvme0n1p2 / ext4 rw 0 0
/dev/nvme0n1p1 /boot/efi vfat rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
tmpfs /run tmpfs rw 0 0
/dev/sdb1 /run/media/me/USB\\040STICK vfat rw 0 0
/dev/sdb1 /mnt/again vfat rw 0 0
server:/export /mnt/share nfs4 rw 0 0
/dev/sdc1 /mnt/again ext4 rw 0 0
garbage
";
        let found = parse_mounts(text);
        let got: Vec<_> = found
            .iter()
            .map(|p| (p.label.as_str(), p.path.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("again", "/mnt/again"),
                ("Root", "/"),
                ("share", "/mnt/share"),
                ("USB STICK", "/run/media/me/USB STICK"),
            ]
        );
    }

    #[test]
    fn labels_and_home_collapsing() {
        assert_eq!(label_for(Path::new("/Volumes/Backup")), "Backup");
        assert_eq!(label_for(Path::new("/")), "Root");
        if let Some(home) = fsops::home_dir() {
            assert_eq!(collapse_home(&home), "~");
            assert_eq!(collapse_home(&home.join("src/x")), "~/src/x");
        }
        assert_eq!(collapse_home(Path::new("/opt/x")), "/opt/x");
    }

    #[test]
    fn down_and_up_start_at_the_ends_and_stop_there() {
        let mut l = list(3);
        assert_eq!(l.up().unwrap().label, "p2", "Up from nothing: the last");
        l.clear_selection();
        assert_eq!(
            l.down().unwrap().label,
            "p0",
            "Down from nothing: the first"
        );
        assert_eq!(l.down().unwrap().label, "p1");
        assert_eq!(l.down().unwrap().label, "p2");
        assert_eq!(l.down().unwrap().label, "p2", "stops at the end");
        assert_eq!(l.up().unwrap().label, "p1");
        l.select(0);
        assert_eq!(l.up().unwrap().label, "p0", "stops at the start");
        assert!(PlaceList::default().down().is_none());
    }

    #[test]
    fn a_list_longer_than_the_window_scrolls_with_the_selection() {
        let mut l = list(12);
        assert_eq!(l.window(VISIBLE), 0..5);
        for _ in 0..5 {
            l.down();
        }
        assert_eq!(l.selected(), Some(4));
        assert_eq!(l.window(VISIBLE), 0..5, "still in view");
        l.down();
        assert_eq!(l.window(VISIBLE), 1..6, "scrolls one row");
        for _ in 0..20 {
            l.down();
        }
        assert_eq!(l.window(VISIBLE), 7..12, "never past the end");
        for _ in 0..20 {
            l.up();
        }
        assert_eq!(l.window(VISIBLE), 0..5);
        assert_eq!(list(3).window(VISIBLE), 0..3, "a short list fits");
        assert_eq!(list(0).window(VISIBLE), 0..0);
        assert_eq!(
            list(12).window(0),
            0..1,
            "a zero-row window still shows one"
        );
    }

    #[test]
    fn only_custom_shortcuts_can_be_removed() {
        let mut l = PlaceList::new(vec![
            place("Disk", PlaceKind::Volume),
            place("a", PlaceKind::Custom),
            place("b", PlaceKind::Custom),
        ]);
        l.select(0);
        assert!(l.remove_selected_custom().is_none());
        assert_eq!(l.len(), 3);
        l.select(2);
        assert_eq!(l.remove_selected_custom().unwrap().label, "b");
        assert_eq!(l.selected(), Some(1), "selection moves to the neighbour");
        assert_eq!(l.remove_selected_custom().unwrap().label, "a");
        assert_eq!(l.selected(), Some(0));
    }

    #[test]
    fn adding_keeps_custom_shortcuts_sorted_and_selects_the_new_one() {
        let mut l = PlaceList::new(vec![
            place("Disk", PlaceKind::Volume),
            place("b", PlaceKind::Custom),
            place("d", PlaceKind::Custom),
        ]);
        l.add_custom(place("c", PlaceKind::Custom));
        let labels: Vec<_> = l.items().iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["Disk", "b", "c", "d"]);
        assert_eq!(l.selected_place().unwrap().label, "c");
        l.add_custom(Place {
            path: "/other".into(),
            ..place("c", PlaceKind::Custom)
        });
        assert_eq!(l.len(), 4, "same label replaces");
        assert_eq!(l.selected_place().unwrap().path, "/other");
    }
}

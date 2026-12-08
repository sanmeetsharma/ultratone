// Windows names these control-type constants in PascalCase.
#![allow(non_upper_case_globals)]
#[cfg(windows)]
use crate::capture::{self, Source};
use crate::playback::Row;
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
#[cfg(windows)]
use windows::core::BOOL;
#[cfg(windows)]
use windows::Win32::{
    Foundation::{HWND, LPARAM},
    System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    UI::{
        Accessibility::*,
        WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
    },
};

#[derive(Clone, Default)]
pub struct Queue {
    pub rows: Vec<Row>,
    pub exposed: bool,
}

#[cfg(windows)]
mod win_queue {
use super::*;

fn spotify_window(pid: u32) -> Option<HWND> {
    unsafe extern "system" fn visit(window: HWND, arg: LPARAM) -> BOOL {
        let (pid, out) = &mut *(arg.0 as *mut (u32, HWND));
        let mut found = 0;
        GetWindowThreadProcessId(window, Some(&mut found));
        if *pid == found && IsWindowVisible(window).as_bool() {
            *out = window;
            BOOL(0)
        } else {
            BOOL(1)
        }
    }
    let mut data = (pid, HWND::default());
    unsafe {
        let _ = EnumWindows(
            Some(visit),
            LPARAM((&mut data as *mut (u32, HWND)) as isize),
        );
    }
    (!data.1.is_invalid()).then_some(data.1)
}

#[derive(Clone)]
struct Node {
    name: String,
    id: String,
    role: UIA_CONTROLTYPE_ID,
    element: IUIAutomationElement,
}

impl Node {
    fn read(element: IUIAutomationElement) -> Self {
        unsafe {
            Self {
                name: element
                    .CurrentName()
                    .map(|name| name.to_string())
                    .unwrap_or_default(),
                id: element
                    .CurrentAutomationId()
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                role: element.CurrentControlType().unwrap_or_default(),
                element,
            }
        }
    }
}

pub fn queue_heading(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "next in queue" | "next up" | "next from" | "queue"
    ) || name.to_ascii_lowercase().starts_with("next from:")
}

fn group_rows(sheet: &IUIAutomationElement, all: &IUIAutomationCondition) -> Vec<Row> {
    unsafe {
        let Ok(children) = sheet.FindAll(TreeScope_Descendants, all) else {
            return vec![];
        };
        let len = children.Length().unwrap_or_default().min(1500);
        let mut rows = Vec::new();
        for i in 0..len {
            let Ok(child) = children.GetElement(i) else {
                continue;
            };
            let role = child.CurrentControlType().unwrap_or_default();
            if !matches!(
                role,
                UIA_DataItemControlTypeId | UIA_ListItemControlTypeId | UIA_TreeItemControlTypeId
            ) {
                continue;
            }
            let Ok(parts) = child.FindAll(TreeScope_Descendants, all) else {
                continue;
            };
            if role == UIA_TreeItemControlTypeId {
                let title = child
                    .CurrentName()
                    .map(|n| n.to_string())
                    .unwrap_or_default();
                if !title.trim().is_empty() {
                    let mut artists = Vec::new();
                    for j in 0..parts.Length().unwrap_or_default().min(55) {
                        let Ok(part) = parts.GetElement(j) else {
                            continue;
                        };
                        if part.CurrentControlType().ok() == Some(UIA_HyperlinkControlTypeId) {
                            let artist = part
                                .CurrentName()
                                .map(|n| n.to_string())
                                .unwrap_or_default();
                            if !artist.trim().is_empty() && !artists.contains(&artist) {
                                artists.push(artist);
                            }
                        }
                    }
                    rows.push(Row {
                        title,
                        artist: artists.join(", "),
                    });
                }
                continue;
            }
            let mut values = Vec::new();
            for j in 0..parts.Length().unwrap_or_default().min(35) {
                let Ok(el) = parts.GetElement(j) else {
                    continue;
                };
                if !matches!(
                    el.CurrentControlType().unwrap_or_default(),
                    UIA_TextControlTypeId | UIA_HyperlinkControlTypeId
                ) {
                    continue;
                }
                let name = el
                    .CurrentName()
                    .map(|name| name.to_string())
                    .unwrap_or_default();
                if !name.is_empty()
                    && !name.chars().all(|c| c.is_ascii_digit() || c == ':')
                    && !values.contains(&name)
                {
                    values.push(name);
                }
            }
            if let Some(title) = values.first() {
                rows.push(Row {
                    title: title.clone(),
                    artist: values.get(1).cloned().unwrap_or_default(),
                });
            }
        }
        rows
    }
}

fn read(api: &IUIAutomation, window: HWND) -> Option<Queue> {
    unsafe {
        let root = api.ElementFromHandle(window).ok()?;
        let all = api.CreateTrueCondition().ok()?;
        let nodes = root.FindAll(TreeScope_Descendants, &all).ok()?;
        let walker = api.ControlViewWalker().ok()?;
        let mut exposed = false;
        let mut rows = Vec::new();
        for i in 0..nodes.Length().ok()?.min(3000) {
            let Ok(el) = nodes.GetElement(i) else {
                continue;
            };
            if !matches!(
                el.CurrentControlType().unwrap_or_default(),
                UIA_ListControlTypeId
                    | UIA_DataGridControlTypeId
                    | UIA_TextControlTypeId
                    | UIA_GroupControlTypeId
                    | UIA_PaneControlTypeId
            ) {
                continue;
            }
            let node = Node::read(el);
            if node.id == "queue-panel" {
                let grids = node.element.FindAll(TreeScope_Children, &all).ok()?;
                for i in 0..grids.Length().ok()? {
                    let Ok(el) = grids.GetElement(i) else {
                        continue;
                    };
                    let grid = Node::read(el);
                    if matches!(
                        grid.role,
                        UIA_DataGridControlTypeId | UIA_ListControlTypeId | UIA_TreeControlTypeId
                    ) && (queue_heading(&grid.name) || grid.name.trim().is_empty())
                    {
                        rows.extend(group_rows(&grid.element, &all));
                    }
                }
                return Some(Queue {
                    rows,
                    exposed: true,
                });
            }
            let queue_id = node.id.contains("queue-tracklist") || node.id.contains("queue-list");
            let list = matches!(node.role, UIA_ListControlTypeId | UIA_DataGridControlTypeId);
            let pane = matches!(node.role, UIA_PaneControlTypeId | UIA_GroupControlTypeId);
            let queue_list = list && (queue_id || queue_heading(&node.name));
            let heading = node.role == UIA_TextControlTypeId
                && queue_heading(&node.name)
                && !node.name.eq_ignore_ascii_case("queue");
            let found = if queue_list {
                Some(group_rows(&node.element, &all))
            } else if heading {
                walker
                    .GetNextSiblingElement(&node.element)
                    .ok()
                    .and_then(|sibling| {
                        let role = sibling.CurrentControlType().ok()?;
                        matches!(role, UIA_ListControlTypeId | UIA_DataGridControlTypeId)
                            .then(|| group_rows(&sibling, &all))
                    })
            } else {
                None
            };
            if let Some(found) = found {
                exposed = true;
                if !found.is_empty() && rows != found {
                    rows.extend(found);
                }
                if queue_id && !rows.is_empty() {
                    break;
                }
            } else if pane && node.name.eq_ignore_ascii_case("queue") {
                exposed = true;
            }
        }
        Some(Queue { rows, exposed })
    }
}

pub fn start(source: Arc<AtomicU8>, latest: Arc<Mutex<Queue>>) {
    thread::spawn(move || {
        if wasapi::initialize_mta().is_err() {
            return;
        }
        let Ok(api) = (unsafe {
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        }) else {
            return;
        };
        loop {
            let selected = Source::from_u8(source.load(Ordering::Relaxed));
            let queue = if matches!(selected, Source::Spotify | Source::System) {
                capture::process(Source::Spotify)
                    .and_then(spotify_window)
                    .and_then(|window| read(&api, window))
            } else {
                None
            };
            *latest.lock().unwrap() = queue.unwrap_or_default();
            thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::queue_heading;
    #[test]
    fn accepts_queue_sections_and_rejects_unrelated_lists() {
        assert!(queue_heading("Next from: Low Light"));
        assert!(queue_heading("Next in queue"));
        assert!(!queue_heading("Recently played"));
        assert!(!queue_heading("Recommended"));
    }

    #[test]
    #[ignore = "requires the queue pane visible in Spotify for Windows"]
    fn reads_the_live_spotify_queue() {
        use super::*;
        wasapi::initialize_mta().unwrap();
        let api = unsafe {
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        }
        .unwrap();
        let window = spotify_window(capture::process(Source::Spotify).unwrap()).unwrap();
        let queue = read(&api, window).unwrap();
        for row in &queue.rows {
            println!("{} / {}", row.title, row.artist);
        }
        assert!(queue.exposed && !queue.rows.is_empty());
        assert!(queue.rows.iter().any(|row| !row.artist.is_empty()));
    }
}
}
#[cfg(windows)]
pub use win_queue::start;

#[cfg(target_os = "macos")]
pub fn start(source: Arc<AtomicU8>, latest: Arc<Mutex<Queue>>) {
    thread::spawn(move || loop {
        let _ = source.load(Ordering::Relaxed);
        *latest.lock().unwrap() = Queue::default();
        thread::sleep(Duration::from_secs(3));
    });
}

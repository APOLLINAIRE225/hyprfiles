//! Live directory monitoring with GIO file monitors.
//!
//! One monitor is kept per directory URI shown in any pane. Events are
//! forwarded to the component as [`AppMsg::DirectoryEvent`] and coalesced by
//! the model with a short debounce; unsupported schemes (e.g. recent:///) are
//! remembered as unavailable rather than retried on every UI update.

use crate::model::{AppModel, AppMsg};
use gtk::gio;
use gtk::gio::prelude::{FileExt, FileMonitorExt};
use gtk::glib;
use gtk::glib::prelude::ObjectExt;
use relm4::ComponentSender;
use std::collections::{BTreeSet, HashMap, HashSet};

struct Watch {
    monitor: gio::FileMonitor,
    handler: glib::SignalHandlerId,
}

pub struct DirectoryWatchers {
    watches: HashMap<String, Watch>,
    failed: HashSet<String>,
}

impl DirectoryWatchers {
    pub fn new() -> Self {
        Self {
            watches: HashMap::new(),
            failed: HashSet::new(),
        }
    }

    pub fn sync(&mut self, desired: &BTreeSet<String>, sender: &ComponentSender<AppModel>) {
        let stale: Vec<String> = self
            .watches
            .keys()
            .filter(|uri| !desired.contains(*uri))
            .cloned()
            .collect();
        for uri in stale {
            if let Some(watch) = self.watches.remove(&uri) {
                watch.monitor.disconnect(watch.handler);
                watch.monitor.cancel();
            }
        }
        self.failed.retain(|uri| desired.contains(uri));

        for uri in desired {
            if self.watches.contains_key(uri) || self.failed.contains(uri) {
                continue;
            }
            let file = gio::File::for_uri(uri);
            match file.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            {
                Ok(monitor) => {
                    let sender = sender.clone();
                    let event_uri = uri.clone();
                    let handler = monitor.connect_changed(move |_, _, _, _| {
                        sender.input(AppMsg::DirectoryEvent {
                            uri: event_uri.clone(),
                        });
                    });
                    self.watches.insert(uri.clone(), Watch { monitor, handler });
                }
                Err(_) => {
                    self.failed.insert(uri.clone());
                }
            }
        }
    }

    pub fn shutdown(&mut self) {
        for (_, watch) in self.watches.drain() {
            watch.monitor.disconnect(watch.handler);
            watch.monitor.cancel();
        }
        self.failed.clear();
    }
}

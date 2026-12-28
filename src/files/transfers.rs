//! Independent, confirmed drop copies keep their own progress and cancellation.
//! The clipboard and OS move dialogs stay on the original serialized path.
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use super::{Browser, Tab};
use crate::{
    Card,
    file_ops::{self, Operation},
};
use eframe::egui;

struct Running {
    destination: PathBuf,
    sources: Vec<PathBuf>,
    card: Card,
    result: Receiver<Result<String, String>>,
}

#[derive(Default)]
pub(super) struct Transfers {
    open: bool,
    active: Vec<Running>,
    finished: VecDeque<(PathBuf, Result<String, String>)>,
}

impl Transfers {
    pub fn busy(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn start(&mut self, owner: isize, operation: Operation) -> Result<(), String> {
        let Operation::Transfer {
            paths,
            destination,
            cut: false,
        } = &operation
        else {
            return Err("Only confirmed copies can start here.".into());
        };
        if self.active.len() >= 4 {
            return Err("Four copies are running. Wait for one to finish, then try again.".into());
        }
        let overlaps =
            |a: &std::path::Path, b: &std::path::Path| a.starts_with(b) || b.starts_with(a);
        if self.active.iter().any(|job| {
            overlaps(destination, &job.destination)
                || paths.iter().any(|p| overlaps(p, &job.destination))
                || job.sources.iter().any(|p| overlaps(p, destination))
        }) {
            return Err("Another copy is using that location. Wait for it to finish first.".into());
        }
        let destination = destination.clone();
        let sources = paths.clone();
        let (send, result) = mpsc::channel();
        let mut card = Card::default();
        let progress = card.follow();
        std::thread::Builder::new()
            .name("filewiz-drop-copy".into())
            .spawn(move || {
                let _ = send.send(file_ops::perform_with(owner, operation, &progress));
            })
            .map_err(|error| format!("Could not start the copy ({error})."))?;
        self.active.push(Running {
            destination,
            sources,
            card,
            result,
        });
        self.open = true;
        Ok(())
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        self.active.retain(|job| {
            let result = match job.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => {
                    Err("The copy worker stopped unexpectedly.".to_owned())
                }
            };
            self.finished.push_front((job.destination.clone(), result));
            self.finished.truncate(20);
            changed = true;
            false
        });
        changed
    }
}

impl Browser {
    pub(super) fn transfer_center(&mut self) {
        self.transfers.open = true;
    }

    pub(super) fn transfers_ui(&mut self, ctx: &egui::Context) {
        if self.transfers.poll() {
            self.sidebar.refresh();
            self.tabs.iter_mut().for_each(Tab::refresh);
            self.status = self
                .transfers
                .finished
                .front()
                .map(|(_, result)| match result {
                    Ok(text) => (text.clone(), false),
                    Err(text) => (text.clone(), true),
                });
        }
        let transfers = &mut self.transfers;
        if transfers.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if !transfers.open {
            return;
        }
        egui::Window::new("Transfers")
            .open(&mut transfers.open)
            .default_width(430.0)
            .default_height(300.0)
            .vscroll(true)
            .show(ctx, |ui| {
                if self.operating && self.copying.visible(ctx) {
                    self.copying.show(ui, false);
                }
                if transfers.active.is_empty() && !self.operating {
                    ui.weak("No transfers running");
                }
                for job in &mut transfers.active {
                    ui.push_id(&job.destination, |ui| {
                        ui.add(egui::Label::new(job.destination.to_string_lossy()).truncate())
                            .on_hover_text(job.destination.to_string_lossy());
                        if job.card.visible(ctx) {
                            job.card.show(ui, false);
                        } else {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Preparing copy…");
                            });
                        }
                        ui.separator();
                    });
                }
                if !transfers.finished.is_empty() {
                    ui.horizontal(|ui| {
                        ui.strong("Recent copies");
                        if ui.button("Clear history").clicked() {
                            transfers.finished.clear();
                        }
                    });
                    for (destination, result) in &transfers.finished {
                        ui.add(egui::Label::new(destination.to_string_lossy()).truncate());
                        match result {
                            Ok(text) => {
                                ui.weak(text);
                            }
                            Err(text) => {
                                ui.colored_label(wiz_ui::palette(ctx).danger, text);
                            }
                        }
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_drop_copies_finish_independently() {
        let root = std::env::temp_dir().join(format!("filewiz-transfers-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut jobs = Transfers::default();
        for folder in ["one", "two"] {
            let destination = root.join(folder);
            std::fs::create_dir(&destination).unwrap();
            let source = root.join(format!("{folder}.txt"));
            std::fs::write(&source, folder).unwrap();
            let copy = || Operation::Transfer {
                paths: vec![source.clone()],
                destination: destination.clone(),
                cut: false,
            };
            jobs.start(0, copy()).unwrap();
            assert!(jobs.start(0, copy()).is_err());
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while jobs.busy() && std::time::Instant::now() < deadline {
            jobs.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!jobs.busy());
        assert_eq!(jobs.finished.len(), 2);
        for (destination, result) in jobs.finished {
            result.unwrap();
            let name = destination.file_name().unwrap().to_str().unwrap();
            let file = format!("{name}.txt");
            assert_eq!(
                std::fs::read_to_string(destination.join(&file)).unwrap(),
                name
            );
            assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), name);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

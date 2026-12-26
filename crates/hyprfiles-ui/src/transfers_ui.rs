//! Transfer manager dock: one row per queued, running, paused or finished job.

use crate::model::{AppModel, JobState, JobUi};
use crate::util;
use crate::widgets::AppWidgets;
use gtk::prelude::*;
use hyprfiles_core::{format_eta, format_size, format_speed};
use relm4::ComponentSender;

/// Re-render the transfer rows when the transfer revision changes.
pub fn sync(model: &AppModel, widgets: &AppWidgets, sender: &ComponentSender<AppModel>) {
    if widgets.transfers_rev.get() == model.transfers_rev {
        return;
    }
    widgets.transfers_rev.set(model.transfers_rev);
    while let Some(child) = widgets.transfers_box.first_child() {
        widgets.transfers_box.remove(&child);
    }
    if model.jobs.is_empty() {
        let empty =
            util::dim_label("No transfers yet. Copy or move files to see their progress here.");
        empty.set_margin_top(8);
        empty.set_margin_bottom(12);
        empty.set_margin_start(12);
        empty.set_margin_end(12);
        widgets.transfers_box.append(&empty);
        return;
    }
    for job in &model.jobs {
        widgets.transfers_box.append(&job_row(model, job, sender));
    }
}

fn job_row(model: &AppModel, job: &JobUi, sender: &ComponentSender<AppModel>) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("hyprfiles-transfer-row");
    row.set_margin_start(10);
    row.set_margin_end(10);
    row.set_margin_top(4);
    row.set_margin_bottom(4);

    let info = gtk::Box::new(gtk::Orientation::Vertical, 2);
    info.set_hexpand(true);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = gtk::Label::new(Some(&job.description));
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_tooltip_text(Some(&job.description));
    let state_text = match job.state {
        JobState::Queued => "Queued",
        JobState::Running => "Running",
        JobState::Paused => "Paused",
        JobState::Finished => {
            if job.report.as_ref().is_some_and(|report| report.cancelled) {
                "Cancelled"
            } else if job
                .report
                .as_ref()
                .is_some_and(|report| !report.errors.is_empty())
            {
                "Finished with errors"
            } else if job.report.as_ref().is_some_and(|report| report.success) {
                "Completed"
            } else {
                "Finished"
            }
        }
    };
    let state_label = gtk::Label::new(Some(state_text));
    state_label.add_css_class("dim-label");
    top.append(&title);
    top.append(&state_label);
    info.append(&top);

    let progress = gtk::ProgressBar::new();
    progress.set_show_text(true);
    let fraction = if job.state == JobState::Finished {
        if job.report.as_ref().is_some_and(|report| report.cancelled) {
            fraction_from(job)
        } else {
            1.0
        }
    } else {
        fraction_from(job)
    };
    progress.set_fraction(fraction.clamp(0.0, 1.0));
    let detail = match job.state {
        JobState::Finished => {
            let report = job.report.as_ref();
            let bytes = report
                .map(|r| r.bytes_transferred)
                .unwrap_or(job.done_bytes);
            let items = report.map(|r| r.items_done).unwrap_or(job.done_items);
            let skipped = report.map(|r| r.skipped).unwrap_or(0);
            let noun = if items == 1 { "item" } else { "items" };
            let mut text = format!("{} · {} {noun}", format_size(bytes), items);
            if skipped > 0 {
                text.push_str(&format!(" · {skipped} skipped"));
            }
            if !job.errors.is_empty() {
                text.push_str(&format!(" · {} errors", job.errors.len()));
            }
            text
        }
        _ => {
            let mut text = format!(
                "{} / {}",
                format_size(job.done_bytes),
                format_size(job.total_bytes.max(job.done_bytes))
            );
            if job.state == JobState::Running {
                text.push_str(&format!(
                    " · {} · {}",
                    format_speed(job.speed_bps),
                    format_eta(job.eta_secs)
                ));
            }
            text
        }
    };
    progress.set_text(Some(&detail));
    info.append(&progress);

    if !job.errors.is_empty() {
        let errors = gtk::Label::new(Some(&format!(
            "{} error(s) — hover for details",
            job.errors.len()
        )));
        errors.add_css_class("dim-label");
        errors.add_css_class("hyprfiles-error-text");
        errors.set_xalign(0.0);
        errors.set_ellipsize(gtk::pango::EllipsizeMode::End);
        errors.set_tooltip_text(Some(&job.errors.join("\n")));
        info.append(&errors);
    }
    row.append(&info);

    let engine = model.engine.clone();
    let job_id = job.id;
    match job.state {
        JobState::Queued | JobState::Running => {
            let pause = util::text_button("Pause", false);
            let e = engine.clone();
            pause.connect_clicked(move |_| {
                let _ = e.pause(job_id);
            });
            let cancel = util::text_button("Cancel", false);
            let e = engine.clone();
            let s = sender.clone();
            cancel.connect_clicked(move |_| {
                if let Err(err) = e.cancel(job_id) {
                    s.input(crate::AppMsg::Status(format!("Could not cancel: {err}")));
                }
            });
            row.append(&pause);
            row.append(&cancel);
        }
        JobState::Paused => {
            let resume = util::text_button("Resume", false);
            let e = engine.clone();
            resume.connect_clicked(move |_| {
                let _ = e.resume(job_id);
            });
            let cancel = util::text_button("Cancel", false);
            let e = engine.clone();
            cancel.connect_clicked(move |_| {
                let _ = e.cancel(job_id);
            });
            row.append(&resume);
            row.append(&cancel);
        }
        JobState::Finished => {
            let failed = job
                .report
                .as_ref()
                .is_some_and(|report| !report.success && !report.cancelled);
            if failed {
                let retry = util::text_button("Retry", false);
                let e = engine.clone();
                let s = sender.clone();
                retry.connect_clicked(move |_| {
                    if let Err(err) = e.retry(job_id) {
                        s.input(crate::AppMsg::Status(format!("Could not retry: {err}")));
                    }
                });
                row.append(&retry);
            }
        }
    }
    row.upcast()
}

fn fraction_from(job: &JobUi) -> f64 {
    if job.total_bytes > 0 {
        job.done_bytes as f64 / job.total_bytes as f64
    } else if job.total_items > 0 {
        job.done_items as f64 / job.total_items as f64
    } else {
        0.0
    }
}

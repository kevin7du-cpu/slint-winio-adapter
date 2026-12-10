use super::Page;
use crate::{Result, native};
use gtk4::{Orientation, gdk, glib, prelude::*};
use winio::handle::AsWindow;

struct Dialog(gtk4::Window);
impl Drop for Dialog {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub(super) fn owner(window: &native::Window) -> gtk4::Window {
    window.as_window().to_gtk().clone().upcast()
}

pub(super) async fn show(
    owner: &gtk4::Window,
    title: &str,
    pages: &[Page],
) -> Result<Option<Vec<(u64, bool)>>> {
    let window = gtk4::Window::builder()
        .title(title)
        .transient_for(owner)
        .modal(true)
        .destroy_with_parent(true)
        .build();
    let dialog = Dialog(window);
    let window = &dialog.0;
    let tabs = gtk4::Notebook::new();
    let mut fields = Vec::new();
    for page in pages {
        let group = gtk4::Box::new(Orientation::Vertical, 9);
        group.set_margin_start(14);
        group.set_margin_end(14);
        group.set_margin_top(14);
        group.set_margin_bottom(14);
        for property in &page.properties {
            let button = gtk4::CheckButton::with_label(&property.label);
            button.set_active(property.checked);
            group.append(&button);
            fields.push((property.id, button));
        }
        tabs.append_page(&group, Some(&gtk4::Label::new(Some(&page.title))));
    }
    tabs.set_hexpand(true);
    tabs.set_vexpand(true);
    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(12);
    root.set_margin_bottom(12);
    root.append(&tabs);
    let actions = gtk4::Box::new(Orientation::Horizontal, 8);
    actions.set_halign(gtk4::Align::End);
    let ok = gtk4::Button::with_label("OK");
    let cancel = gtk4::Button::with_label("Cancel");
    ok.add_css_class("suggested-action");
    actions.append(&cancel);
    actions.append(&ok);
    root.append(&actions);
    window.set_child(Some(&root));
    window.set_default_widget(Some(&ok));

    let (send, response) = async_channel::bounded(1);
    let accept = send.clone();
    ok.connect_clicked(move |_| {
        let _ = accept.try_send(true);
    });
    let reject = send.clone();
    cancel.connect_clicked(move |_| {
        let _ = reject.try_send(false);
    });
    let close = send.clone();
    window.connect_close_request(move |_| {
        let _ = close.try_send(false);
        glib::Propagation::Stop
    });
    let destroy = send.clone();
    window.connect_destroy(move |_| {
        let _ = destroy.try_send(false);
    });
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            let _ = send.try_send(false);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    window.present();
    let accepted = response.recv().await?;
    let values = accepted.then(|| {
        fields
            .into_iter()
            .map(|(id, field)| (id, field.is_active()))
            .collect()
    });
    drop(dialog);
    Ok(values)
}

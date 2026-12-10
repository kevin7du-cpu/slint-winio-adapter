use super::{CivilDateTime, Kind, Result};
use async_channel::{Receiver, Sender};
use gtk4::{Orientation, SpinButtonUpdatePolicy, accessible::Property, glib, prelude::*};
use std::{cell::Cell, rc::Rc};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

struct Events {
    value: Cell<CivilDateTime>,
    suppressed: Cell<bool>,
    changed: Sender<()>,
}

impl Events {
    fn publish(&self, value: CivilDateTime) {
        if !self.suppressed.get() && self.value.replace(value) != value {
            let _ = self.changed.try_send(());
        }
    }

    fn select(&self, calendar: &gtk4::Calendar, button: Option<&gtk4::MenuButton>) -> bool {
        if self.suppressed.get() {
            return false;
        }
        let current = self.value.get();
        let Ok(value) = selected_date(calendar, current.hour, current.minute) else {
            // GtkCalendar can display years earlier than the portable control range.
            if let Ok(date) = utc_date(current) {
                self.suppressed.set(true);
                calendar.select_day(&date);
                self.suppressed.set(false);
            }
            return false;
        };
        if let Some(button) = button {
            display_date(button, value);
        }
        self.publish(value);
        true
    }
}

struct TimeFields {
    date_button: gtk4::MenuButton,
    hour: gtk4::SpinButton,
    minute: gtk4::SpinButton,
    popover: gtk4::Popover,
}

type Signal = (glib::Object, glib::SignalHandlerId);

pub(super) struct Backend {
    parent: gtk4::Fixed,
    root: gtk4::Widget,
    calendar: gtk4::Calendar,
    time: Option<TimeFields>,
    preferred: Size,
    events: Rc<Events>,
    receiver: Receiver<()>,
    signals: Vec<Signal>,
}

impl Backend {
    pub(super) fn new(parent: impl AsContainer, kind: Kind) -> Result<Self> {
        let parent = parent.as_container().to_gtk().clone();
        let calendar = match kind {
            Kind::Month => {
                // GTK suppresses accessible names on the default Generic role.
                gtk4::Calendar::builder()
                    .accessible_role(gtk4::AccessibleRole::Group)
                    .build()
            }
            Kind::DateTime => gtk4::Calendar::new(),
        };
        let initial = selected_date(&calendar, 0, 0)?;
        let (changed, receiver) = async_channel::bounded(1);
        let events = Rc::new(Events {
            value: Cell::new(initial),
            suppressed: Cell::new(false),
            changed,
        });
        let mut signals = Vec::new();
        let (root, time): (gtk4::Widget, _) = match kind {
            Kind::DateTime => {
                calendar.set_widget_name("paperdesk-date-time-calendar");
                let (field, time) = date_time_field(&calendar, &events, &mut signals);
                (field.upcast(), Some(time))
            }
            Kind::Month => {
                calendar.set_widget_name("paperdesk-month-calendar");
                connect_month_signals(&calendar, &events, &mut signals);
                (calendar.clone().upcast(), None)
            }
        };
        parent.put(&root, 0., 0.);
        let (_, natural_width, _, _) = root.measure(Orientation::Horizontal, -1);
        let (_, natural_height, _, _) = root.measure(Orientation::Vertical, natural_width);
        let preferred = Size::new(f64::from(natural_width), f64::from(natural_height));

        Ok(Self {
            parent,
            root,
            calendar,
            time,
            preferred,
            events,
            receiver,
            signals,
        })
    }

    pub(super) fn set_identity(&self, id: &str, label: &str) {
        self.root.set_widget_name(id);
        if let Some(time) = &self.time {
            time.date_button.set_widget_name(&format!("{id}-date"));
            time.date_button.update_property(&[Property::Label(label)]);
            time.hour.set_widget_name(&format!("{id}-hours"));
            time.hour.update_property(&[Property::Label(&format!("{label} hours"))]);
            time.minute.set_widget_name(&format!("{id}-minutes"));
            time.minute.update_property(&[Property::Label(&format!("{label} minutes"))]);
        } else {
            self.calendar.update_property(&[Property::Label(label)]);
        }
    }

    pub(super) fn preferred_size(&self) -> Result<Size> {
        // Measure before setting a size request, so the previous layout cannot
        // become a larger intrinsic minimum on the next pass.
        Ok(self.preferred)
    }

    pub(super) fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        self.parent.move_(&self.root, origin.x, origin.y);
        let width = size.width.ceil().max(1.) as i32;
        let height = size.height.ceil().max(1.) as i32;
        if self.root.width_request() != width || self.root.height_request() != height {
            self.root.set_size_request(width, height);
        }
        Ok(())
    }

    pub(super) fn set_visible(&self, visible: bool) -> Result<()> {
        if !visible && let Some(time) = &self.time {
            time.popover.popdown();
        }
        self.root.set_visible(visible);
        Ok(())
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<()> {
        if !enabled && let Some(time) = &self.time {
            time.popover.popdown();
        }
        self.root.set_sensitive(enabled);
        Ok(())
    }

    pub(super) fn value(&self) -> Result<CivilDateTime> {
        Ok(self.events.value.get())
    }

    pub(super) fn set_value(&self, value: CivilDateTime) -> Result<()> {
        let date = utc_date(value)?;
        self.events.suppressed.set(true);
        // GTK4 4.16 uses select_day; set_date was introduced in 4.20.
        self.calendar.select_day(&date);
        if let Some(time) = &self.time {
            display_date(&time.date_button, value);
            time.hour.set_value(value.hour.into());
            time.minute.set_value(value.minute.into());
            time.hour.set_text(&format!("{:02}", value.hour));
            time.minute.set_text(&format!("{:02}", value.minute));
        }
        if self.events.value.replace(value) != value {
            // A model update supersedes an undelivered user snapshot.
            let _ = self.receiver.try_recv();
        }
        self.events.suppressed.set(false);
        Ok(())
    }

    pub(super) async fn wait_changed(&self) {
        let _ = self.receiver.recv().await;
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        for (object, handler) in self.signals.drain(..) {
            object.disconnect(handler);
        }
        if let Some(time) = &self.time {
            time.popover.popdown();
        }
        if self.root.parent().as_ref() == Some(self.parent.upcast_ref()) {
            self.parent.remove(&self.root);
        }
    }
}

fn selected_date(calendar: &gtk4::Calendar, hour: u8, minute: u8) -> Result<CivilDateTime> {
    // GTK's calendar month is zero-based. Reading the civil components
    // directly avoids applying the host time zone to the selected date.
    CivilDateTime {
        year: calendar.year().try_into()?,
        month: (calendar.month() + 1).try_into()?,
        day: calendar.day().try_into()?,
        hour,
        minute,
    }
    .validate()
}

fn utc_date(value: CivilDateTime) -> Result<glib::DateTime> {
    Ok(glib::DateTime::from_utc(
        value.year.into(),
        value.month.into(),
        value.day.into(),
        0,
        0,
        0.,
    )?)
}

fn display_date(button: &gtk4::MenuButton, date: CivilDateTime) {
    let label = format!("{:04}-{:02}-{:02}", date.year, date.month, date.day);
    if button.label().as_deref() != Some(label.as_str()) {
        button.set_label(&label);
    }
}

fn connect_month_signals(
    calendar: &gtk4::Calendar,
    events: &Rc<Events>,
    signals: &mut Vec<Signal>,
) {
    let state = Rc::clone(events);
    let day = calendar.connect_day_selected(move |calendar| {
        state.select(calendar, None);
    });
    let state = Rc::clone(events);
    let month = calendar.connect_month_notify(move |calendar| {
        state.select(calendar, None);
    });
    let state = Rc::clone(events);
    let year = calendar.connect_year_notify(move |calendar| {
        state.select(calendar, None);
    });

    signals.extend([day, month, year].map(|handler| (calendar.clone().upcast(), handler)));
}

fn date_time_field(
    calendar: &gtk4::Calendar,
    events: &Rc<Events>,
    signals: &mut Vec<Signal>,
) -> (gtk4::Box, TimeFields) {
    let popover = gtk4::Popover::new();
    let picker = gtk4::Box::new(Orientation::Vertical, 8);
    let select = gtk4::Button::with_label("Select date");
    select.set_widget_name("paperdesk-date-time-select");
    picker.append(calendar);
    picker.append(&select);
    popover.set_child(Some(&picker));

    let date_button = gtk4::MenuButton::new();
    date_button.set_widget_name("paperdesk-date-time-date");
    date_button.set_hexpand(true);
    date_button.set_popover(Some(&popover));
    display_date(&date_button, events.value.get());

    let state = Rc::clone(events);
    let button = date_button.downgrade();
    let day = calendar.connect_day_selected(move |calendar| {
        state.select(calendar, button.upgrade().as_ref());
    });
    signals.push((calendar.clone().upcast(), day));

    // GTK's day-selected signal can be silent when a month change carried the
    // highlighted day forward. The button still commits that exact day.
    let state = Rc::clone(events);
    let selected_calendar = calendar.clone();
    let date = date_button.downgrade();
    let popup = popover.downgrade();
    let click = select.connect_clicked(move |_| {
        if state.select(&selected_calendar, date.upgrade().as_ref())
            && let Some(popup) = popup.upgrade()
        {
            popup.popdown();
        }
    });
    signals.push((select.upcast(), click));

    let hour = time_spin(
        "paperdesk-date-time-hour",
        "Hour",
        23.,
        events,
        signals,
        true,
    );
    let minute = time_spin(
        "paperdesk-date-time-minute",
        "Minute",
        59.,
        events,
        signals,
        false,
    );
    let field = gtk4::Box::new(Orientation::Horizontal, 6);
    field.append(&date_button);
    field.append(&hour);
    field.append(&gtk4::Label::new(Some(":")));
    field.append(&minute);

    (
        field,
        TimeFields {
            date_button,
            hour,
            minute,
            popover,
        },
    )
}

fn time_spin(
    name: &str,
    label: &str,
    max: f64,
    events: &Rc<Events>,
    signals: &mut Vec<Signal>,
    is_hour: bool,
) -> gtk4::SpinButton {
    let spin = gtk4::SpinButton::with_range(0., max, 1.);
    spin.set_widget_name(name);
    spin.update_property(&[Property::Label(label)]);
    spin.set_width_chars(2);
    spin.set_max_width_chars(2);
    spin.set_numeric(true);
    spin.set_update_policy(SpinButtonUpdatePolicy::IfValid);
    let output = spin.connect_output(|spin| {
        spin.set_text(&format!("{:02}", spin.value_as_int()));
        glib::Propagation::Stop
    });
    let state = Rc::clone(events);
    let changed = spin.connect_value_changed(move |spin| {
        if let Ok(value) = u8::try_from(spin.value_as_int()) {
            let mut next = state.value.get();
            if is_hour {
                next.hour = value;
            } else {
                next.minute = value;
            }
            state.publish(next);
        }
    });
    signals.extend([output, changed].map(|handler| (spin.clone().upcast(), handler)));
    spin
}

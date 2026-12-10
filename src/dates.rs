//! Native date and time fields and month calendars.
use crate::{Node, Result, widget_layout::WidgetLayout};
use futures_util::{FutureExt, future::LocalBoxFuture};
use std::{cell::RefCell, rc::Rc};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

#[cfg(target_os = "linux")]
mod gtk;
#[cfg(target_os = "linux")]
use gtk::Backend;
#[cfg(target_os = "macos")]
mod appkit;
#[cfg(target_os = "macos")]
use appkit::Backend;
#[cfg(windows)]
mod win32;
#[cfg(windows)]
use win32::Backend;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

impl CivilDateTime {
    /// Parse the generated form's local civil date or minute-precision timestamp.
    pub fn parse_iso(raw: &str, with_time: bool) -> Result<Self> {
        if !raw.is_ascii() || raw.len() != if with_time { 16 } else { 10 }
            || &raw[4..5] != "-" || &raw[7..8] != "-"
            || (with_time && (&raw[10..11] != " " || &raw[13..14] != ":"))
        {
            return Err("Expected an ISO civil date or date and time".into());
        }
        let value = Self {
            year: raw[..4].parse()?,
            month: raw[5..7].parse()?,
            day: raw[8..10].parse()?,
            hour: if with_time { raw[11..13].parse()? } else { 0 },
            minute: if with_time { raw[14..16].parse()? } else { 0 },
        };
        if value.iso(with_time) != raw {
            return Err("Expected an ISO civil date or date and time".into());
        }
        value.validate()
    }

    pub fn iso(self, with_time: bool) -> String {
        let date = format!("{:04}-{:02}-{:02}", self.year, self.month, self.day);
        if with_time { format!("{date} {:02}:{:02}", self.hour, self.minute) } else { date }
    }

    fn validate(self) -> Result<Self> {
        if !(1601..=9999).contains(&self.year)
            || !(1..=12).contains(&self.month)
            || self.day == 0
            || self.day > month_length(self.year, self.month)
            || self.hour >= 24
            || self.minute >= 60
        {
            return Err("Date or time is outside the supported Gregorian range".into());
        }
        Ok(self)
    }

    fn date_only(self) -> Self {
        Self {
            hour: 0,
            minute: 0,
            ..self
        }
    }
}

fn month_length(year: u16, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    DateTime,
    Month,
}

type DateHandler = Rc<dyn Fn(CivilDateTime) -> Result<()>>;

struct DateState {
    backend: Backend,
    kind: Kind,
    on_change: RefCell<Option<DateHandler>>,
}

impl DateState {
    fn value(&self) -> Result<CivilDateTime> {
        let value = self.backend.value()?.validate()?;
        Ok(match self.kind {
            Kind::DateTime => value,
            Kind::Month => value.date_only(),
        })
    }
}

impl WidgetLayout for DateState {
    fn preferred_size(&self) -> Result<Size> {
        self.backend.preferred_size()
    }

    fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        self.backend.set_rect(origin, size)
    }

    fn set_visible(&self, visible: bool) -> Result<()> {
        self.backend.set_visible(visible)
    }

    fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.backend.set_enabled(enabled)
    }

    fn wait_changed(&self) -> LocalBoxFuture<'_, ()> {
        self.backend.wait_changed().boxed_local()
    }

    fn publish_change(&self) -> Result<()> {
        let handler = self.on_change.borrow().clone();
        if let Some(handler) = handler {
            handler(self.value()?)?;
        }
        Ok(())
    }
}

/// Typed handle for a platform-native date field or month calendar.
#[derive(Clone)]
pub struct DateControl {
    state: Rc<DateState>,
    node: Node,
}

impl DateControl {
    pub fn node(&self) -> &Node {
        &self.node
    }

    pub fn value(&self) -> Result<CivilDateTime> {
        self.state.value()
    }

    pub fn set_value(&self, value: CivilDateTime) -> Result<()> {
        let value = value.validate()?;
        self.state.backend.set_value(match self.state.kind {
            Kind::DateTime => value,
            Kind::Month => value.date_only(),
        })
    }

    /// Apply a stable automation name and accessible label on GTK.
    #[cfg(target_os = "linux")]
    pub fn set_identity(&self, id: &str, label: &str) {
        self.state.backend.set_identity(id, label);
    }

    pub fn on_change(&self, handler: impl Fn(CivilDateTime) -> Result<()> + 'static) {
        *self.state.on_change.borrow_mut() = Some(Rc::new(handler));
    }
}

fn make(parent: impl AsContainer, kind: Kind, value: CivilDateTime) -> Result<DateControl> {
    value.validate()?;
    let state = Rc::new(DateState {
        backend: Backend::new(parent, kind)?,
        kind,
        on_change: RefCell::new(None),
    });
    let node = Node::native_widget(state.clone());
    let control = DateControl { state, node };
    control.set_value(value)?;
    Ok(control)
}

pub fn date_time_picker(parent: impl AsContainer, value: CivilDateTime) -> Result<DateControl> {
    make(parent, Kind::DateTime, value)
}

pub fn month_calendar(parent: impl AsContainer, value: CivilDateTime) -> Result<DateControl> {
    make(parent, Kind::Month, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_validate_leap_centuries_and_time() {
        let leap = CivilDateTime {
            year: 2000,
            month: 2,
            day: 29,
            hour: 23,
            minute: 59,
        };
        assert!(leap.validate().is_ok());
        assert!(CivilDateTime { year: 1900, ..leap }.validate().is_err());
        assert!(CivilDateTime { hour: 24, ..leap }.validate().is_err());
        assert!(CivilDateTime { year: 1600, ..leap }.validate().is_err());
    }
}

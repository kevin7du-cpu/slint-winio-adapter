use super::{CivilDateTime, Kind, Result};
use async_channel::{Receiver, Sender};
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::AnyObject, sel,
};
use objc2_app_kit::{NSDatePicker, NSDatePickerElementFlags, NSDatePickerStyle, NSView};
use objc2_foundation::{
    MainThreadMarker, NSCalendar, NSCalendarIdentifierGregorian, NSCalendarUnit, NSDateComponents,
    NSObject, NSPoint, NSRect, NSSize, NSTimeZone,
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaperDeskAppKitDateObserver"]
    #[ivars = Sender<()>]
    struct DateObserver;

    impl DateObserver {
        #[unsafe(method(paperDeskDateChanged:))]
        fn changed(&self, _sender: &AnyObject) {
            let _ = self.ivars().try_send(());
        }
    }
);

pub(super) struct Backend {
    picker: Retained<NSDatePicker>,
    parent: Retained<NSView>,
    calendar: Retained<NSCalendar>,
    kind: Kind,
    receiver: Receiver<()>,
    _observer: Retained<DateObserver>,
}

impl Backend {
    pub(super) fn new(parent: impl AsContainer, kind: Kind) -> Result<Self> {
        let main = MainThreadMarker::new().ok_or("AppKit date controls require the main thread")?;
        let calendar = NSCalendar::calendarWithIdentifier(unsafe { NSCalendarIdentifierGregorian })
            .ok_or("AppKit could not initialize the Gregorian calendar")?;
        let timezone = NSTimeZone::timeZoneForSecondsFromGMT(0);
        calendar.setTimeZone(&timezone);

        let picker = NSDatePicker::new(main);
        picker.setCalendar(Some(&calendar));
        picker.setTimeZone(Some(&timezone));
        match kind {
            Kind::DateTime => {
                picker.setDatePickerStyle(NSDatePickerStyle::TextFieldAndStepper);
                picker.setDatePickerElements(
                    NSDatePickerElementFlags::YearMonthDay | NSDatePickerElementFlags::HourMinute,
                );
            }
            Kind::Month => {
                picker.setDatePickerStyle(NSDatePickerStyle::ClockAndCalendar);
                picker.setDatePickerElements(NSDatePickerElementFlags::YearMonthDay);
            }
        }
        let (signal, receiver) = async_channel::bounded(1);
        let observer = main.alloc::<DateObserver>().set_ivars(signal);
        let observer: Retained<DateObserver> = unsafe { msg_send![super(observer), init] };
        unsafe {
            picker.setTarget(Some(&observer));
            picker.setAction(Some(sel!(paperDeskDateChanged:)));
        }
        let parent = parent.as_container().as_app_kit().clone();
        parent.addSubview(&picker);
        Ok(Self {
            picker,
            parent,
            calendar,
            kind,
            receiver,
            _observer: observer,
        })
    }

    pub(super) fn preferred_size(&self) -> Result<Size> {
        let size = self.picker.intrinsicContentSize();
        let floor = match self.kind {
            Kind::DateTime => crate::calibration::FIELD_MIN_HEIGHT,
            Kind::Month => 168.,
        };
        Ok(Size::new(size.width.max(192.), size.height.max(floor)))
    }

    pub(super) fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        let bounds = self.parent.bounds();
        let x = bounds.origin.x + origin.x;
        let y = bounds.origin.y
            + if self.parent.isFlipped() {
                origin.y
            } else {
                bounds.size.height - origin.y - size.height
            };
        self.picker.setFrame(NSRect::new(
            NSPoint::new(x, y),
            NSSize::new(size.width, size.height),
        ));
        Ok(())
    }

    pub(super) fn set_visible(&self, visible: bool) -> Result<()> {
        self.picker.setHidden(!visible);
        Ok(())
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.picker.setEnabled(enabled);
        Ok(())
    }

    pub(super) fn value(&self) -> Result<CivilDateTime> {
        let components = self.calendar.components_fromDate(
            NSCalendarUnit::Year
                | NSCalendarUnit::Month
                | NSCalendarUnit::Day
                | NSCalendarUnit::Hour
                | NSCalendarUnit::Minute,
            &self.picker.dateValue(),
        );
        Ok(CivilDateTime {
            year: components.year().try_into()?,
            month: components.month().try_into()?,
            day: components.day().try_into()?,
            hour: components.hour().try_into()?,
            minute: components.minute().try_into()?,
        })
    }

    pub(super) fn set_value(&self, value: CivilDateTime) -> Result<()> {
        let components = NSDateComponents::new();
        components.setEra(1);
        components.setYear(value.year as isize);
        components.setMonth(value.month.into());
        components.setDay(value.day.into());
        components.setHour(value.hour.into());
        components.setMinute(value.minute.into());
        components.setSecond(0);
        let date = self
            .calendar
            .dateFromComponents(&components)
            .ok_or("AppKit rejected the Gregorian date")?;
        self.picker.setDateValue(&date);
        Ok(())
    }

    pub(super) async fn wait_changed(&self) {
        let _ = self.receiver.recv().await;
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        unsafe { self.picker.setTarget(None) };
        self.picker.removeFromSuperview();
    }
}

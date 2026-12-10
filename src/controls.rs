//! The same Winio controls are compiled against the selected native backend.
#[cfg(windows)]
use super::calibration::win32 as metrics;
use super::{Result, native};
use winio::{
    handle::{AsContainer, AsWidget},
    primitive::{HAlign, Point, Size},
};

pub enum Control {
    Label(native::Label),
    Button(native::Button),
    Check(native::CheckBox),
    Radio(native::RadioButton),
    Choice(native::ComboBox),
    Entry(native::Edit),
    Frame(native::GroupBox),
}

macro_rules! each {
    ($this:expr, $w:ident => $call:expr) => {
        match $this {
            Control::Label($w) => $call,
            Control::Button($w) => $call,
            Control::Check($w) => $call,
            Control::Radio($w) => $call,
            Control::Choice($w) => $call,
            Control::Entry($w) => $call,
            Control::Frame($w) => $call,
        }
    };
}

impl Control {
    pub fn label(parent: impl AsContainer, text: &str) -> Result<Self> {
        let mut w = native::Label::new(parent)?;
        w.set_text(text)?;
        w.set_halign(HAlign::Left)?;
        Ok(Self::Label(w))
    }
    pub fn button(parent: impl AsContainer, text: &str) -> Result<Self> {
        let mut w = native::Button::new(parent)?;
        w.set_text(text)?;
        Ok(Self::Button(w))
    }
    pub fn check(parent: impl AsContainer, text: &str, radio: bool) -> Result<Self> {
        if radio {
            let mut w = native::RadioButton::new(parent)?;
            w.set_text(text)?;
            Ok(Self::Radio(w))
        } else {
            let mut w = native::CheckBox::new(parent)?;
            w.set_text(text)?;
            Ok(Self::Check(w))
        }
    }
    pub fn choice(parent: impl AsContainer, values: &[&str]) -> Result<Self> {
        let mut w = native::ComboBox::new(parent)?;
        for (i, text) in values.iter().enumerate() {
            w.insert(i, text)?;
        }
        Ok(Self::Choice(w))
    }
    pub fn entry(parent: impl AsContainer) -> Result<Self> {
        Ok(Self::Entry(native::Edit::new(parent)?))
    }
    pub fn frame(parent: impl AsContainer, text: &str) -> Result<Self> {
        let mut w = native::GroupBox::new(parent)?;
        w.set_text(text)?;
        Ok(Self::Frame(w))
    }
    pub fn text(&self) -> Result<String> {
        Ok(each!(self, w => w.text())?)
    }
    pub fn set_text(&mut self, text: &str) -> Result<()> {
        if self.text()? != text {
            each!(self, w => w.set_text(text))?;
        }
        Ok(())
    }
    pub fn preferred_size(&self) -> Result<Size> {
        #[cfg(windows)]
        super::platform::ensure_control_font(self.hwnd())?;
        let size = each!(self, w => w.preferred_size())?;
        #[cfg(windows)]
        return Ok(match self {
            Self::Button(_) => Size::new(
                (size.width + metrics::BUTTON_PADDING).max(metrics::BUTTON_MIN_WIDTH),
                size.height.max(metrics::BUTTON_MIN_HEIGHT),
            ),
            Self::Choice(_) => Size::new((size.width + 12.).max(100.), metrics::FIELD_MIN_HEIGHT),
            Self::Entry(_) => Size::new(
                size.width.max(100.),
                size.height.max(metrics::FIELD_MIN_HEIGHT),
            ),
            Self::Check(_) | Self::Radio(_) => {
                Size::new(size.width + 4., size.height.max(metrics::TOGGLE_MIN_HEIGHT))
            }
            Self::Label(_) => {
                Size::new(size.width + 2., size.height.max(metrics::LABEL_MIN_HEIGHT))
            }
            _ => size,
        });
        #[cfg(not(windows))]
        Ok(size)
    }
    pub fn set_icon(&mut self, bytes: &[u8]) -> Result<()> {
        if let Self::Button(button) = self {
            let image = image::load_from_memory(bytes)?.resize_exact(
                20,
                20,
                image::imageops::FilterType::Lanczos3,
            );
            button.set_icon(Some(&native::Image::try_from(image)?))?;
            super::platform::configure_button_icon(button)?;
        }
        Ok(())
    }
    pub fn set_label_size(&mut self, size: f64) -> Result<()> {
        if let Self::Label(label) = self {
            let mut font = label.font()?;
            font.size = size;
            font.bold = false;
            label.set_font(font)?;
            #[cfg(windows)]
            super::platform::set_control_font(label.as_widget().as_win32(), size)?;
        }
        Ok(())
    }
    pub fn set_rect(&mut self, p: Point, s: Size) -> Result<()> {
        each!(&mut *self, w => w.set_loc(p))?;
        #[cfg(windows)]
        if let Self::Choice(combo) = self {
            return super::platform::size_combo(combo, s);
        }
        each!(self, w => w.set_size(s))?;
        #[cfg(windows)]
        if let Self::Frame(frame) = self {
            super::platform::lower_group_frame(frame)?;
        }
        Ok(())
    }
    pub fn set_visible(&mut self, on: bool) -> Result<()> {
        // Set the control's own visibility even while its parent window is hidden.
        each!(self, w => w.set_visible(on))?;
        Ok(())
    }
    pub fn set_enabled(&mut self, on: bool) -> Result<()> {
        match self {
            Self::Button(w) => w.set_enabled(on)?,
            Self::Check(w) => w.set_enabled(on)?,
            Self::Radio(w) => w.set_enabled(on)?,
            Self::Choice(w) => w.set_enabled(on)?,
            Self::Entry(w) => w.set_enabled(on)?,
            _ => {}
        }
        Ok(())
    }
    pub fn is_enabled(&self) -> Result<bool> {
        Ok(match self {
            Self::Button(w) => w.is_enabled()?,
            Self::Check(w) => w.is_enabled()?,
            Self::Radio(w) => w.is_enabled()?,
            Self::Choice(w) => w.is_enabled()?,
            Self::Entry(w) => w.is_enabled()?,
            _ => true,
        })
    }
    pub fn checked(&self) -> Result<bool> {
        match self {
            Self::Check(w) => Ok(w.is_checked()?),
            Self::Radio(w) => Ok(w.is_checked()?),
            _ => Err("Expected a checkbox".into()),
        }
    }
    pub fn set_checked(&mut self, on: bool) -> Result<()> {
        if self.checked()? == on {
            return Ok(());
        }
        match self {
            Self::Check(w) => w.set_checked(on)?,
            Self::Radio(w) => w.set_checked(on)?,
            _ => return Err("Expected a checkbox".into()),
        }
        Ok(())
    }
    pub fn selection(&self) -> Result<i32> {
        if let Self::Choice(w) = self {
            Ok(w.selection()?
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(-1))
        } else {
            Err("Expected a dropdown".into())
        }
    }
    pub fn set_selection(&mut self, index: i32) -> Result<()> {
        if self.selection()? == index {
            return Ok(());
        }
        if let Self::Choice(w) = self {
            // Both native backends use the all-bits-set index for no selection.
            w.set_selection(usize::try_from(index).unwrap_or(usize::MAX))?;
            Ok(())
        } else {
            Err("Expected a dropdown".into())
        }
    }
    pub fn set_values(&mut self, values: &[String]) -> Result<()> {
        if let Self::Choice(w) = self {
            let unchanged = w.len()? == values.len()
                && values
                    .iter()
                    .enumerate()
                    .all(|(i, v)| w.get(i).is_ok_and(|old| old == *v));
            if !unchanged {
                w.clear()?;
                for (i, v) in values.iter().enumerate() {
                    w.insert(i, v)?;
                }
            }
            Ok(())
        } else {
            Err("Expected a dropdown".into())
        }
    }
    pub fn set_hint(&mut self, hint: &str) -> Result<()> {
        if let Self::Entry(w) = self {
            w.set_hint(hint)?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    pub async fn wait_event(&self) {
        match self {
            Self::Button(w) => w.wait_click().await,
            Self::Check(w) => w.wait_click().await,
            Self::Radio(w) => w.wait_click().await,
            Self::Choice(w) => w.wait_select().await,
            Self::Entry(w) => w.wait_change().await,
            _ => std::future::pending().await,
        }
    }
    #[cfg(target_os = "linux")]
    pub fn gtk_widget(&self) -> gtk4::Widget {
        each!(self, w => w.as_widget().to_gtk().clone())
    }
    #[cfg(target_os = "macos")]
    pub fn appkit_view(&self) -> objc2::rc::Retained<objc2_app_kit::NSView> {
        each!(self, w => w.as_widget().as_app_kit().clone())
    }
    #[cfg(windows)]
    pub fn hwnd(&self) -> windows_sys::Win32::Foundation::HWND {
        each!(self, w => w.as_widget().as_win32())
    }
}

#[cfg(windows)]
impl Drop for Control {
    fn drop(&mut self) {
        super::platform::forget_control_font(self.hwnd());
    }
}

//! An animation clip recorded as opaque RGBA frames and shown in a native view.
use crate::{Node, Result, widget_layout::WidgetLayout};
use futures_util::{FutureExt, future::LocalBoxFuture};
use image::RgbaImage;
use std::{rc::Rc, time::Duration};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

#[cfg(windows)]
#[path = "animation/avi.rs"]
mod avi;
#[cfg(windows)]
#[path = "animation/win32.rs"]
mod backend;
#[cfg(target_os = "macos")]
#[path = "animation/appkit.rs"]
mod backend;
#[cfg(target_os = "linux")]
#[path = "animation/gtk.rs"]
mod backend;

/// Prepare a sequence. On Windows this creates an owned temporary AVI before
/// the clip is mounted in the desktop control.
pub struct Clip {
    width: u32,
    height: u32,
    #[cfg(not(windows))]
    delay: Duration,
    #[cfg(not(windows))]
    frames: Vec<RgbaImage>,
    #[cfg(windows)]
    file: avi::ClipFile,
}

impl Clip {
    pub fn new(frames: Vec<RgbaImage>, delay: Duration) -> Result<Self> {
        let Some(first) = frames.first() else {
            return Err("An animation needs at least two frames".into());
        };
        let (width, height) = first.dimensions();
        let milliseconds = delay.as_millis();
        if !(2..=u16::MAX as usize).contains(&frames.len())
            || width == 0
            || height == 0
            || width > i16::MAX as u32
            || height > i16::MAX as u32
            || milliseconds == 0
            || milliseconds > u128::from(u32::MAX / 1000)
            || frames.iter().any(|frame| {
                frame.dimensions() != (width, height) || frame.pixels().any(|pixel| pixel[3] != 255)
            })
        {
            return Err("Animation frames must be opaque, equally sized, and use a supported frame interval".into());
        }
        #[cfg(windows)]
        let file = avi::ClipFile::new(&frames, milliseconds as u32)?;
        Ok(Self {
            width,
            height,
            #[cfg(not(windows))]
            delay: Duration::from_millis(milliseconds as u64),
            #[cfg(not(windows))]
            frames,
            #[cfg(windows)]
            file,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

struct State {
    view: backend::Control,
    size: Size,
}

impl WidgetLayout for State {
    fn preferred_size(&self) -> Result<Size> {
        Ok(self.size)
    }

    fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        self.view.allocate(origin, size)
    }

    fn set_visible(&self, visible: bool) -> Result<()> {
        self.view.show(visible);
        Ok(())
    }

    fn set_enabled(&self, _enabled: bool) -> Result<()> {
        Ok(())
    }

    fn wait_changed(&self) -> LocalBoxFuture<'_, ()> {
        std::future::pending().boxed_local()
    }

    fn publish_change(&self) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
pub struct Animation {
    state: Rc<State>,
    node: Node,
}

impl Animation {
    pub fn new(parent: impl AsContainer, name: &str, clip: Clip) -> Result<Self> {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err("Animation needs a single-line accessible name".into());
        }
        let size = Size::new(f64::from(clip.width), f64::from(clip.height));
        let state = Rc::new(State {
            view: backend::Control::new(parent, name, clip)?,
            size,
        });
        let node = Node::native_widget(state.clone());
        Ok(Self { state, node })
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    /// Play on a loop without blocking the desktop event loop.
    pub fn play(&self) -> Result<()> {
        self.state.view.play()
    }

    pub fn stop(&self) {
        self.state.view.stop();
    }

    pub fn is_playing(&self) -> bool {
        self.state.view.is_playing()
    }
}

#[cfg(not(windows))]
struct Playback {
    timer: crate::slint::Timer,
    frames: crate::image_list::ImageList,
    delay: Duration,
}

#[cfg(not(windows))]
impl Playback {
    fn new(clip: Clip) -> Result<Self> {
        Ok(Self {
            timer: Default::default(),
            frames: crate::image_list::ImageList::new(clip.width, clip.height, clip.frames)?,
            delay: clip.delay,
        })
    }

    fn play(&self, show: impl Fn(&crate::image_list::ImageList, usize) + 'static) {
        if self.timer.running() {
            return;
        }
        let images = self.frames.clone();
        let frame = std::cell::Cell::new(0);
        show(&images, 0);
        self.timer
            .start(crate::slint::TimerMode::Repeated, self.delay, move || {
                let next = (frame.get() + 1) % images.len();
                frame.set(next);
                show(&images, next);
            });
    }
}

#[cfg(not(windows))]
impl Drop for Playback {
    fn drop(&mut self) {
        self.timer.stop();
    }
}

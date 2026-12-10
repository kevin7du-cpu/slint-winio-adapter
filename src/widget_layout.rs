//! Measured native widgets that deliver changes on the host UI loop.
use crate::Result;
use futures_util::future::LocalBoxFuture;
use winio::primitive::{Point, Size};

pub(crate) trait WidgetLayout {
    fn preferred_size(&self) -> Result<Size>;
    fn set_rect(&self, origin: Point, size: Size) -> Result<()>;
    fn set_visible(&self, visible: bool) -> Result<()>;
    fn set_enabled(&self, enabled: bool) -> Result<()>;
    fn wait_changed(&self) -> LocalBoxFuture<'_, ()>;
    fn publish_change(&self) -> Result<()>;
}

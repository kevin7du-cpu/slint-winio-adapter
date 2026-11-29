//! Standalone Slint color regression using the same renderer checks as PaperDesk.
use paperdesk_winio_adapter::{
    Graphics, Result, Viewer, native, platform,
    rendering::Surface,
    slint::{self, ComponentHandle},
    winio::{
        self,
        primitive::{Point, Rect, Size},
    },
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

slint::slint! {
    export component ColorFixture inherits Window {
        title: "Viewer color test";
        background: #f4f4f4;
        Rectangle { x: 0; y: 0; width: 32px; height: 32px; background: #2767aa; }
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let graphics = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("--wgpu") => Graphics::Wgpu,
        Some("--software") => Graphics::Software,
        _ => return Err("Usage: viewer_colors --wgpu|--software NEW_OUTPUT_DIRECTORY".into()),
    };
    let output = PathBuf::from(args.next().ok_or("A new output directory is required")?);
    std::fs::create_dir(&output)?;
    winio::ui::App::builder()
        .name("org.paperdesk.winio.colors")
        .build()?
        .block_on(platform::drive(check(graphics, &output)))
}

async fn check(graphics: Graphics, output: &Path) -> Result<()> {
    let native_window = native::Window::new()?;
    let (mut surface, renderer) = Surface::new(&native_window, graphics).await?;
    let window = RefCell::new(native_window);
    let (sender, events) = async_channel::unbounded();
    let viewer = Viewer::install(renderer, sender, "")?;
    let fixture = ColorFixture::new()?;
    fixture.show()?;
    while let Ok(event) = events.try_recv() {
        if !viewer.dispatch(event, &window)? {
            return Err("Window closed before the color check".into());
        }
    }
    viewer.layout(
        &mut surface.canvas,
        Rect::new(Point::zero(), Size::new(100., 100.)),
        platform::scale(&window.borrow()),
    )?;
    slint::platform::update_timers_and_animations();
    viewer.verify_colors(&surface, output, [39, 103, 170])?;
    fixture.hide()?;
    window.borrow_mut().set_visible(false)?;
    println!(
        "Viewer color regression passed using {}",
        surface.description
    );
    Ok(())
}

//! An immutable same-size collection of images backed by the desktop toolkit.
use crate::Result;
use image::RgbaImage;
use std::rc::Rc;

#[derive(Clone)]
pub struct ImageList {
    width: u32,
    height: u32,
    images: Rc<backend::Images>,
}

impl ImageList {
    /// Read RGBA images in their supplied order. Consumers use zero-based indexes.
    pub fn new(width: u32, height: u32, images: Vec<RgbaImage>) -> Result<Self> {
        if width == 0
            || height == 0
            || width > i32::MAX as u32 / 4
            || height > i32::MAX as u32
            || images.len() > i32::MAX as usize
            || images
                .iter()
                .any(|image| image.dimensions() != (width, height))
        {
            return Err("An image list requires valid, identical image dimensions".into());
        }
        Ok(Self {
            width,
            height,
            images: Rc::new(backend::Images::new(width, height, images)?),
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn len(&self) -> usize {
        self.images.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Borrow the native list handle for the lifetime of this ImageList.
    /// Native consumers that take ownership must detach or mark the list shared.
    #[cfg(windows)]
    pub fn as_win32(&self) -> windows_sys::Win32::UI::Controls::HIMAGELIST {
        self.images.0
    }

    #[cfg(target_os = "macos")]
    pub fn as_appkit(&self, index: usize) -> Option<&objc2_app_kit::NSImage> {
        self.images.0.get(index).map(|image| &**image)
    }

    #[cfg(target_os = "linux")]
    pub fn as_gtk(&self, index: usize) -> Option<&gtk4::gdk::MemoryTexture> {
        self.images.0.get(index)
    }
}

#[cfg(target_os = "linux")]
mod backend {
    use super::{Result, RgbaImage};
    use gtk4::{gdk, glib};

    pub(super) struct Images(pub(super) Vec<gdk::MemoryTexture>);
    impl Images {
        pub(super) fn new(width: u32, height: u32, images: Vec<RgbaImage>) -> Result<Self> {
            let images = images
                .into_iter()
                .map(|image| {
                    let bytes = glib::Bytes::from_owned(image.into_raw());
                    gdk::MemoryTexture::new(
                        width as i32,
                        height as i32,
                        gdk::MemoryFormat::R8g8b8a8,
                        &bytes,
                        width as usize * 4,
                    )
                })
                .collect();
            Ok(Self(images))
        }

        pub(super) fn len(&self) -> usize {
            self.0.len()
        }
    }
}

#[cfg(target_os = "macos")]
mod backend {
    use super::{Result, RgbaImage};
    use image::{ImageEncoder, codecs::png::PngEncoder};
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSData, NSSize};

    pub(super) struct Images(pub(super) Vec<Retained<NSImage>>);
    impl Images {
        pub(super) fn new(width: u32, height: u32, images: Vec<RgbaImage>) -> Result<Self> {
            let main =
                MainThreadMarker::new().ok_or("AppKit image lists require the main thread")?;
            let images = images
                .into_iter()
                .map(|image| -> Result<_> {
                    let mut encoded = Vec::new();
                    PngEncoder::new(&mut encoded).write_image(
                        image.as_raw(),
                        width,
                        height,
                        image::ExtendedColorType::Rgba8,
                    )?;
                    let image = NSImage::initWithData(main.alloc(), &NSData::from_vec(encoded))
                        .ok_or("AppKit could not read an image list item")?;
                    image.setSize(NSSize::new(f64::from(width), f64::from(height)));
                    Ok(image)
                })
                .collect::<Result<_>>()?;
            Ok(Self(images))
        }

        pub(super) fn len(&self) -> usize {
            self.0.len()
        }
    }
}

#[cfg(windows)]
mod backend {
    use super::{Result, RgbaImage};
    use std::{io, mem::MaybeUninit, ptr::null_mut};
    use windows_sys::Win32::{
        Graphics::Gdi::{BI_RGB, BITMAPINFO, CreateDIBSection, DIB_RGB_COLORS, DeleteObject},
        UI::Controls::{
            HIMAGELIST, ILC_COLOR32, ImageList_Add, ImageList_Create, ImageList_Destroy,
            ImageList_GetImageCount,
        },
    };

    pub(super) struct Images(pub(super) HIMAGELIST);
    impl Drop for Images {
        fn drop(&mut self) {
            // SAFETY: This wrapper owns the image list handle.
            unsafe {
                ImageList_Destroy(self.0);
            }
        }
    }

    impl Images {
        pub(super) fn new(width: u32, height: u32, images: Vec<RgbaImage>) -> Result<Self> {
            let byte_count = width
                .checked_mul(height)
                .and_then(|pixels| pixels.checked_mul(4))
                .filter(|bytes| *bytes as usize <= isize::MAX as usize)
                .ok_or("Win32 image dimensions exceed the bitmap size limit")?;
            let pixel_count = (byte_count / 4) as usize;
            // SAFETY: Dimensions and count were validated before narrowing.
            let handle = unsafe {
                ImageList_Create(
                    width as i32,
                    height as i32,
                    ILC_COLOR32,
                    images.len() as i32,
                    1,
                )
            };
            if handle == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let images_handle = Self(handle);
            for (index, image) in images.into_iter().enumerate() {
                let mut info = BITMAPINFO::default();
                info.bmiHeader.biSize = size_of_val(&info.bmiHeader) as u32;
                info.bmiHeader.biWidth = width as i32;
                info.bmiHeader.biHeight = -(height as i32);
                info.bmiHeader.biPlanes = 1;
                info.bmiHeader.biBitCount = 32;
                info.bmiHeader.biCompression = BI_RGB;
                info.bmiHeader.biSizeImage = byte_count;
                let mut data = null_mut();
                // SAFETY: The bitmap info and output pointer are valid for GDI.
                let bitmap = unsafe {
                    CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut data, null_mut(), 0)
                };
                if bitmap.is_null() || data.is_null() {
                    if !bitmap.is_null() {
                        // SAFETY: Release the owned partial result, if any.
                        unsafe {
                            DeleteObject(bitmap);
                        }
                    }
                    return Err(io::Error::last_os_error().into());
                }
                // SAFETY: This 32-bit DIB has four bytes per pixel with no row padding.
                // Its checked size is representable, and the bitmap owns the allocation.
                let target = unsafe {
                    std::slice::from_raw_parts_mut(data.cast::<MaybeUninit<[u8; 4]>>(), pixel_count)
                };
                for (source, target) in image.pixels().zip(target) {
                    let [red, green, blue, opacity] = source.0;
                    let alpha = u16::from(opacity);
                    let premultiply = |byte: u8| ((u16::from(byte) * alpha + 127) / 255) as u8;
                    target.write([premultiply(blue), premultiply(green), premultiply(red), opacity]);
                }
                // SAFETY: ImageList_Add copies the bitmap before we release its storage.
                let added = unsafe {
                    let added = ImageList_Add(handle, bitmap, null_mut());
                    DeleteObject(bitmap);
                    added
                };
                if added != index as i32 {
                    return Err("Win32 rejected an image list bitmap".into());
                }
            }
            Ok(images_handle)
        }

        pub(super) fn len(&self) -> usize {
            // SAFETY: The wrapper still owns the handle.
            unsafe { ImageList_GetImageCount(self.0).max(0) as usize }
        }
    }
}

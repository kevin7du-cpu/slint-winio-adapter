//! Shared composition using Winio's measured StackPanel and Grid layouts.
use super::{Result, controls::Control, widget_layout::WidgetLayout};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use winio::{
    layout::{Grid, GridLength, LayoutChild, StackPanel},
    primitive::{Failable, Layoutable, Margin, Orient, Point, Rect, Size, VAlign},
};

#[derive(Debug)]
pub struct LayoutFailure(String);
impl std::fmt::Display for LayoutFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for LayoutFailure {}
fn failure(e: impl std::fmt::Display) -> LayoutFailure {
    LayoutFailure(e.to_string())
}

#[derive(Clone)]
pub struct Node(Rc<Data>);
struct Data {
    kind: Kind,
    rect: Cell<Rect>,
    grow: Cell<bool>,
    visible: Cell<bool>,
    applied_visibility: Cell<Option<bool>>,
    applied_enabled: Cell<Option<bool>>,
    native_enabled: Cell<bool>,
    native_host_enabled: Cell<bool>,
    min_width: Cell<f64>,
}
enum Kind {
    Widget(Rc<RefCell<Control>>),
    NativeWidget(Rc<dyn WidgetLayout>),
    Stack {
        orient: Orient,
        spacing: f64,
        children: RefCell<Vec<Node>>,
    },
    Field {
        label: Node,
        control: Node,
        extra: RefCell<Vec<Node>>,
    },
    Group {
        frame: Node,
        content: Node,
    },
    Positioned(RefCell<Vec<(Node, Rect)>>),
    Space(Size),
}
impl Node {
    fn new(kind: Kind) -> Self {
        Self(Rc::new(Data {
            kind,
            rect: Cell::new(Rect::zero()),
            grow: Cell::new(false),
            visible: Cell::new(true),
            applied_visibility: Cell::new(None),
            applied_enabled: Cell::new(None),
            native_enabled: Cell::new(true),
            native_host_enabled: Cell::new(true),
            min_width: Cell::new(0.),
        }))
    }
    pub(crate) fn native_widget(widget: Rc<dyn WidgetLayout>) -> Self {
        Self::new(Kind::NativeWidget(widget))
    }
    pub fn widget(control: Control) -> Self {
        Self::new(Kind::Widget(Rc::new(RefCell::new(control))))
    }
    pub fn space(size: Size) -> Self {
        Self::new(Kind::Space(size))
    }
    /// A region with authored logical positions and toolkit-measured minimums.
    pub fn positioned() -> Self {
        Self::new(Kind::Positioned(RefCell::new(Vec::new())))
    }

    pub fn place(&self, node: &Node, rect: Rect) {
        if let Kind::Positioned(children) = &self.0.kind {
            children.borrow_mut().push((node.clone(), rect));
        }
    }

    pub fn column(spacing: f64) -> Self {
        Self::stack(Orient::Vertical, spacing)
    }
    pub fn row(spacing: f64) -> Self {
        Self::stack(Orient::Horizontal, spacing)
    }
    fn stack(orient: Orient, spacing: f64) -> Self {
        Self::new(Kind::Stack {
            orient,
            spacing,
            children: RefCell::new(Vec::new()),
        })
    }
    pub fn field(label: Node, control: Node) -> Self {
        Self::new(Kind::Field {
            label,
            control,
            extra: RefCell::new(Vec::new()),
        })
    }
    pub fn group(frame: Node, content: Node) -> Self {
        Self::new(Kind::Group { frame, content })
    }
    pub fn append(&self, child: &Node) {
        match &self.0.kind {
            Kind::Stack { children, .. } => children.borrow_mut().push(child.clone()),
            Kind::Field { extra, .. } => extra.borrow_mut().push(child.clone()),
            _ => {}
        }
    }
    pub fn set_hexpand(&self, on: bool) {
        self.0.grow.set(on);
    }
    pub fn minimum_width(&self, width: f64) {
        self.0.min_width.set(width);
    }
    pub fn control(&self) -> Result<Rc<RefCell<Control>>> {
        match &self.0.kind {
            Kind::Widget(c) => Ok(c.clone()),
            _ => Err("This layout node is not a native control".into()),
        }
    }
    pub fn set_text(&self, text: &str) -> Result<()> {
        self.control()?.borrow_mut().set_text(text)
    }
    pub fn set_placeholder_text(&self, text: &str) -> Result<()> {
        self.control()?.borrow_mut().set_hint(text)
    }
    pub fn set_sensitive(&self, enabled: bool) -> Result<()> {
        if let Kind::Widget(c) = &self.0.kind
            && self.0.applied_enabled.get() != Some(enabled)
        {
            c.borrow_mut().set_enabled(enabled)?;
            self.0.applied_enabled.set(Some(enabled));
        } else if let Kind::NativeWidget(widget) = &self.0.kind {
            self.0.native_enabled.set(enabled);
            self.apply_native_enabled(widget)?;
        }
        for child in self.children() {
            child.set_sensitive(enabled)?;
        }
        Ok(())
    }
    fn apply_native_enabled(&self, widget: &Rc<dyn WidgetLayout>) -> Result<()> {
        let enabled = self.0.native_enabled.get() && self.0.native_host_enabled.get();
        if self.0.applied_enabled.get() != Some(enabled) {
            widget.set_enabled(enabled)?;
            self.0.applied_enabled.set(Some(enabled));
        }
        Ok(())
    }

    pub(crate) fn set_native_host_enabled(&self, enabled: bool) -> Result<()> {
        if let Kind::NativeWidget(widget) = &self.0.kind {
            self.0.native_host_enabled.set(enabled);
            self.apply_native_enabled(widget)?;
        }
        for child in self.children() {
            child.set_native_host_enabled(enabled)?;
        }
        Ok(())
    }

    pub fn set_visible(&self, visible: bool) -> Result<()> {
        self.0.visible.set(visible);
        if let Kind::Widget(c) = &self.0.kind
            && self.0.applied_visibility.get() != Some(visible)
        {
            c.borrow_mut().set_visible(visible)?;
            self.0.applied_visibility.set(Some(visible));
        } else if let Kind::NativeWidget(widget) = &self.0.kind
            && self.0.applied_visibility.get() != Some(visible)
        {
            widget.set_visible(visible)?;
            self.0.applied_visibility.set(Some(visible));
        }
        for child in self.children() {
            child.set_visible(visible)?;
        }
        Ok(())
    }
    fn collect_native_widgets(&self, widgets: &mut Vec<Rc<dyn WidgetLayout>>) {
        if let Kind::NativeWidget(widget) = &self.0.kind {
            widgets.push(widget.clone());
        }
        for child in self.children() {
            child.collect_native_widgets(widgets);
        }
    }

    pub(crate) async fn wait_native_change(&self) -> Rc<dyn WidgetLayout> {
        let mut widgets = Vec::new();
        self.collect_native_widgets(&mut widgets);
        if widgets.is_empty() {
            return std::future::pending().await;
        }
        let listeners = widgets.iter().map(|widget| widget.wait_changed());
        let (_, index, pending) = futures_util::future::select_all(listeners).await;
        drop(pending);
        widgets[index].clone()
    }

    pub fn bounds(&self) -> Rect {
        self.0.rect.get()
    }
    pub fn same_node(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn anchor_native_toolbar(&self) {
        if let Kind::Widget(control) = &self.0.kind {
            crate::platform::anchor_toolbar_view(&control.borrow().appkit_view());
        }
        for child in self.children() {
            child.anchor_native_toolbar();
        }
    }
    fn children(&self) -> Vec<Node> {
        match &self.0.kind {
            Kind::Stack { children, .. } => children.borrow().clone(),
            Kind::Field {
                label,
                control,
                extra,
            } => {
                let mut result = vec![label.clone(), control.clone()];
                result.extend(extra.borrow().iter().cloned());
                result
            }
            Kind::Group { frame, content } => vec![frame.clone(), content.clone()],
            Kind::Positioned(nodes) => nodes.borrow().iter().map(|(node, _)| node.clone()).collect(),
            _ => Vec::new(),
        }
    }
    fn stack_layout(
        &self,
        orient: Orient,
        spacing: f64,
        rect: Option<Rect>,
    ) -> std::result::Result<Size, LayoutFailure> {
        let mut children: Vec<_> = self
            .children()
            .into_iter()
            .filter(|c| c.0.visible.get())
            .collect();
        let mut panel = StackPanel::new(orient);
        for (i, child) in children.iter_mut().enumerate() {
            let grow = child.0.grow.get();
            let margin = if i == 0 {
                Margin::zero()
            } else if orient == Orient::Horizontal {
                Margin::new(0., 0., 0., spacing)
            } else {
                Margin::new(spacing, 0., 0., 0.)
            };
            panel
                .push(child)
                .grow(grow)
                .margin(margin)
                .valign(VAlign::Center)
                .finish();
        }
        if let Some(rect) = rect {
            panel.set_rect(rect).map_err(failure)?;
        }
        panel.child_preferred_size().map_err(failure)
    }
    fn field_layout(&self, rect: Option<Rect>) -> std::result::Result<Size, LayoutFailure> {
        let mut children = self.children();
        let mut columns = vec![GridLength::Auto, GridLength::Stretch(1.)];
        columns.extend((2..children.len()).map(|_| GridLength::Auto));
        let mut grid = Grid::new(columns, vec![GridLength::Auto]);
        for (i, child) in children.iter_mut().enumerate() {
            let margin = if i == 0 {
                Margin::zero()
            } else {
                Margin::new(0., 0., 0., super::calibration::FIELD_GAP)
            };
            grid.push(child)
                .column(i)
                .margin(margin)
                .valign(VAlign::Center)
                .finish();
        }
        if let Some(rect) = rect {
            grid.set_rect(rect).map_err(failure)?;
        }
        grid.child_preferred_size().map_err(failure)
    }
}
impl Failable for Node {
    type Error = LayoutFailure;
}
impl Layoutable for Node {
    fn loc(&self) -> std::result::Result<Point, LayoutFailure> {
        Ok(self.0.rect.get().origin)
    }
    fn size(&self) -> std::result::Result<Size, LayoutFailure> {
        Ok(self.0.rect.get().size)
    }
    fn set_loc(&mut self, p: Point) -> std::result::Result<(), LayoutFailure> {
        self.set_rect(Rect::new(p, self.0.rect.get().size))
    }
    fn set_size(&mut self, s: Size) -> std::result::Result<(), LayoutFailure> {
        self.set_rect(Rect::new(self.0.rect.get().origin, s))
    }
    fn set_rect(&mut self, rect: Rect) -> std::result::Result<(), LayoutFailure> {
        let previous = self.0.rect.get();
        self.0.rect.set(rect);
        match &self.0.kind {
            Kind::Widget(c) => {
                // Reapplying an unchanged GTK allocation invalidates its render node.
                // Containers still measure each pass because fonts/text can change.
                if previous != rect {
                    c.borrow_mut()
                        .set_rect(rect.origin, rect.size)
                        .map_err(failure)?;
                }
            }
            Kind::NativeWidget(widget) if previous != rect => {
                widget.set_rect(rect.origin, rect.size).map_err(failure)?;
            }
            Kind::NativeWidget(_) => {}
            Kind::Stack {
                orient, spacing, ..
            } => {
                self.stack_layout(*orient, *spacing, Some(rect))?;
            }
            Kind::Field { .. } => {
                self.field_layout(Some(rect))?;
            }
            Kind::Group { frame, content } => {
                frame.clone().set_rect(rect)?;
                content.clone().set_rect(Rect::new(
                    rect.origin + winio::primitive::Vector::new(10., 24.),
                    Size::new(
                        (rect.size.width - 20.).max(0.),
                        (rect.size.height - 34.).max(0.),
                    ),
                ))?;
            }
            Kind::Positioned(children) => {
                for (node, bounds) in children.borrow().iter() {
                    let minimum = node.min_size()?;
                    node.clone().set_rect(Rect::new(
                        rect.origin + bounds.origin.to_vector(),
                        Size::new(bounds.size.width.max(minimum.width), bounds.size.height.max(minimum.height)),
                    ))?;
                }
            }
            Kind::Space(_) => {}
        }
        Ok(())
    }
    fn preferred_size(&self) -> std::result::Result<Size, LayoutFailure> {
        let mut size = match &self.0.kind {
            Kind::Widget(c) => c.borrow().preferred_size().map_err(failure)?,
            Kind::NativeWidget(widget) => widget.preferred_size().map_err(failure)?,
            Kind::Stack {
                orient, spacing, ..
            } => self.stack_layout(*orient, *spacing, None)?,
            Kind::Field { .. } => self.field_layout(None)?,
            Kind::Group { content, .. } => {
                let s = content.preferred_size()?;
                Size::new(s.width + 20., s.height + 34.)
            }
            Kind::Positioned(children) => {
                let mut extent = Size::zero();
                for (node, rect) in children.borrow().iter() {
                    let minimum = node.min_size()?;
                    extent.width = extent.width.max(rect.origin.x + rect.size.width.max(minimum.width));
                    extent.height = extent.height.max(rect.origin.y + rect.size.height.max(minimum.height));
                }
                extent
            }
            Kind::Space(s) => *s,
        };
        size.width = size.width.max(self.0.min_width.get());
        Ok(size)
    }
    fn min_size(&self) -> std::result::Result<Size, LayoutFailure> {
        let mut size = self.preferred_size()?;
        if self.0.grow.get() {
            size.width = self.0.min_width.get();
        }
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_measurements_keep_scan_after_new_folder() {
        for (folder_width, scan_width) in [(105., 100.), (128., 116.), (174., 151.)] {
            let folder = Node::space(Size::new(folder_width, 32.));
            let scan = Node::space(Size::new(scan_width, 32.));
            let search = Node::space(Size::new(160., 32.));
            search.set_hexpand(true);
            let mut row = Node::row(8.);
            row.append(&folder);
            row.append(&scan);
            row.append(&search);
            row.set_rect(Rect::new(Point::new(8., 40.), Size::new(980., 32.)))
                .unwrap();
            assert_eq!(scan.bounds().origin.x, folder.bounds().max_x() + 8.);
            assert_eq!(scan.bounds().origin.y, folder.bounds().origin.y);
            assert!(search.bounds().size.width >= 160.);
            assert!(search.bounds().max_x() <= 988.);
        }
    }
    #[test]
    fn field_measures_long_labels_without_overlapping_the_dropdown() {
        let label = Node::space(Size::new(245., 20.));
        let control = Node::space(Size::new(140., 30.));
        let extra = Node::space(Size::new(80., 30.));
        let mut field = Node::field(label.clone(), control.clone());
        field.append(&extra);
        field
            .set_rect(Rect::new(Point::zero(), Size::new(600., 30.)))
            .unwrap();
        assert!(control.bounds().origin.x >= label.bounds().max_x() + 8.);
        assert!(extra.bounds().origin.x >= control.bounds().max_x() + 8.);
        assert!(extra.bounds().max_x() <= 600.);
    }
}

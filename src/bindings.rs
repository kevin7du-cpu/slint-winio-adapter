//! Shared control/model bindings; native notifications are checked against the
//! model so programmatic reflection cannot become a user edit.
use super::{Result, controls::Control, layout::Node, native, platform};
#[cfg(not(windows))]
use futures_util::{FutureExt, future::select_all};
use slint::Model;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

type Reflection<U> = Box<dyn Fn(&U) -> Result<()>>;
type Handler<U> = Box<dyn Fn(&U, &Node) -> Result<()>>;
type Condition<U> = fn(&U) -> bool;

// Only reflect model changes. A native edit may be queued while another control's
// event is handled; writing the unchanged model back would erase that edit.
fn reflect_changed<U: 'static, T: PartialEq + Clone + 'static>(
    get: impl Fn(&U) -> T + 'static,
    apply: impl Fn(T) -> Result<()> + 'static,
) -> Reflection<U> {
    let previous = RefCell::new(None);
    Box::new(move |ui| {
        let value = get(ui);
        if previous.borrow().as_ref() != Some(&value) {
            apply(value.clone())?;
            *previous.borrow_mut() = Some(value);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_model_values_do_not_overwrite_pending_native_edits() {
        let native_value = Rc::new(std::cell::Cell::new(0));
        let observed = native_value.clone();
        let reflect = reflect_changed(
            |model: &i32| *model,
            move |value| {
                observed.set(value);
                Ok(())
            },
        );
        reflect(&3).unwrap();
        assert_eq!(native_value.get(), 3);
        native_value.set(5);
        reflect(&3).unwrap();
        assert_eq!(native_value.get(), 5);
        reflect(&8).unwrap();
        assert_eq!(native_value.get(), 8);
    }
}

pub struct Bindings<U> {
    #[cfg(windows)]
    notifications: RefCell<Option<platform::ControlEvents>>,
    pub window: Rc<RefCell<native::Window>>,
    nodes: RefCell<HashMap<&'static str, Node>>,
    events: RefCell<Vec<(&'static str, Node, Handler<U>)>>,
    reflections: RefCell<Vec<Reflection<U>>>,
    image_lists: RefCell<Vec<crate::image_list::ImageList>>,
    conditions: RefCell<Vec<(Node, Condition<U>)>>,
    error: RefCell<Option<String>>,
    scope: &'static str,
}
impl<U: 'static> Bindings<U> {
    pub fn new(window: Rc<RefCell<native::Window>>, scope: &'static str) -> Self {
        Self {
            #[cfg(windows)]
            notifications: RefCell::new(None),
            window,
            nodes: RefCell::new(HashMap::new()),
            events: RefCell::new(Vec::new()),
            reflections: RefCell::new(Vec::new()),
            image_lists: RefCell::default(),
            conditions: RefCell::new(Vec::new()),
            error: RefCell::new(None),
            scope,
        }
    }
    fn remember(&self, result: Result<Control>) -> Node {
        #[cfg(windows)]
        let result = result.and_then(|control| {
            // Apply the normal-weight, visually matched Windows body font.
            super::platform::set_control_font(
                control.hwnd(),
                f64::from(super::calibration::BODY_FONT_PX),
            )?;
            Ok(control)
        });
        match result {
            Ok(control) => Node::widget(control),
            Err(e) => {
                if self.error.borrow().is_none() {
                    *self.error.borrow_mut() = Some(e.to_string());
                }
                Node::space(winio::primitive::Size::zero())
            }
        }
    }
    pub fn finish(&self) -> Result<()> {
        if let Some(error) = self.error.borrow().as_ref() {
            Err(error.clone().into())
        } else {
            #[cfg(windows)]
            if self.notifications.borrow().is_none() {
                let controls = self
                    .events
                    .borrow()
                    .iter()
                    .map(|(id, node, _)| (*id, node.clone()))
                    .collect::<Vec<_>>();
                *self.notifications.borrow_mut() = Some(platform::ControlEvents::new(
                    &self.window.borrow(),
                    &controls,
                )?);
            }
            Ok(())
        }
    }
    fn register(&self, id: &'static str, node: &Node) {
        if self.nodes.borrow_mut().insert(id, node.clone()).is_some() {
            *self.error.borrow_mut() = Some(format!("Duplicate native control id: {id}"));
        }
        if let Err(error) = platform::style_control(node, id, self.scope) {
            *self.error.borrow_mut() = Some(error.to_string());
        }
    }
    fn event(
        &self,
        id: &'static str,
        node: &Node,
        handler: impl Fn(&U, &Node) -> Result<()> + 'static,
    ) {
        self.events
            .borrow_mut()
            .push((id, node.clone(), Box::new(handler)));
    }
    pub fn label(&self, text: &str) -> Node {
        self.remember(Control::label(&*self.window.borrow(), text))
    }
    pub fn button(&self, id: &'static str, text: &str, action: impl Fn(&U) + 'static) -> Node {
        let node = self.remember(Control::button(&*self.window.borrow(), text));
        self.register(id, &node);
        self.event(id, &node, move |ui, _| {
            action(ui);
            Ok(())
        });
        node
    }
    pub fn check(
        &self,
        id: &'static str,
        text: &str,
        get: fn(&U) -> bool,
        set: impl Fn(&U, bool) + 'static,
    ) -> Node {
        self.check_impl(id, text, get, set, false)
    }
    pub fn radio(
        &self,
        id: &'static str,
        text: &str,
        get: fn(&U) -> bool,
        set: impl Fn(&U, bool) + 'static,
    ) -> Node {
        self.check_impl(id, text, get, set, true)
    }
    fn check_impl(
        &self,
        id: &'static str,
        text: &str,
        get: fn(&U) -> bool,
        set: impl Fn(&U, bool) + 'static,
        radio: bool,
    ) -> Node {
        let node = self.remember(Control::check(&*self.window.borrow(), text, radio));
        self.register(id, &node);
        self.event(id, &node, move |ui, n| {
            let value = n.control()?.borrow().checked()?;
            if value != get(ui) {
                set(ui, value);
            }
            Ok(())
        });
        let copy = node.clone();
        self.reflections
            .borrow_mut()
            .push(reflect_changed(get, move |value| {
                copy.control()?.borrow_mut().set_checked(value)
            }));
        node
    }
    pub fn entry(
        &self,
        id: &'static str,
        get: fn(&U) -> slint::SharedString,
        set: impl Fn(&U, slint::SharedString) + 'static,
    ) -> Node {
        let node = self.remember(Control::entry(&*self.window.borrow()));
        node.set_hexpand(true);
        node.minimum_width(80.);
        self.register(id, &node);
        self.event(id, &node, move |ui, n| {
            let value = n.control()?.borrow().text()?;
            if value != get(ui).as_str() {
                set(ui, value.into());
            }
            Ok(())
        });
        let copy = node.clone();
        self.reflections
            .borrow_mut()
            .push(reflect_changed(get, move |value| {
                copy.set_text(value.as_str())
            }));
        node
    }
    pub fn choice(
        &self,
        id: &'static str,
        values: &[&str],
        get: fn(&U) -> i32,
        set: impl Fn(&U, i32) + 'static,
    ) -> Node {
        let node = self.remember(Control::choice(&*self.window.borrow(), values));
        node.set_hexpand(true);
        node.minimum_width(100.);
        self.register(id, &node);
        self.bind_selection(id, &node, get, set, Rc::new(std::cell::Cell::new(0)));
        node
    }
    fn bind_selection(
        &self,
        id: &'static str,
        node: &Node,
        get: fn(&U) -> i32,
        set: impl Fn(&U, i32) + 'static,
        generation: Rc<std::cell::Cell<u64>>,
    ) {
        self.event(id, node, move |ui, n| {
            let value = n.control()?.borrow().selection()?;
            if value != get(ui) {
                set(ui, value);
            }
            Ok(())
        });
        let copy = node.clone();
        self.reflections.borrow_mut().push(reflect_changed(
            move |ui| (get(ui), generation.get()),
            move |(value, _)| copy.control()?.borrow_mut().set_selection(value),
        ));
    }
    pub fn model_choice(
        &self,
        id: &'static str,
        model: fn(&U) -> slint::ModelRc<slint::SharedString>,
        get: fn(&U) -> i32,
        set: impl Fn(&U, i32) + 'static,
    ) -> Node {
        let node = self.remember(Control::choice(&*self.window.borrow(), &[]));
        node.set_hexpand(true);
        node.minimum_width(100.);
        self.register(id, &node);
        let copy = node.clone();
        let generation = Rc::new(std::cell::Cell::new(0u64));
        let version = generation.clone();
        self.reflections.borrow_mut().push(reflect_changed(
            move |ui| model(ui).iter().map(|v| v.to_string()).collect::<Vec<_>>(),
            move |values| {
                copy.control()?.borrow_mut().set_values(&values)?;
                version.set(version.get().wrapping_add(1));
                Ok(())
            },
        ));
        self.bind_selection(id, &node, get, set, generation);
        node
    }
    pub fn text(&self, id: &'static str, get: fn(&U) -> slint::SharedString) -> Node {
        let node = self.label("");
        self.register(id, &node);
        let copy = node.clone();
        self.reflections
            .borrow_mut()
            .push(Box::new(move |ui| copy.set_text(get(ui).as_str())));
        node
    }
    pub fn reflect_text(&self, node: &Node, get: impl Fn(&U) -> &'static str + 'static) {
        let node = node.clone();
        self.reflections
            .borrow_mut()
            .push(reflect_changed(get, move |text| node.set_text(text)));
    }
    /// Reflect a generated form value into a native date widget when it changes.
    pub fn retain_image_list(&self, images: crate::image_list::ImageList) {
        self.image_lists.borrow_mut().push(images);
    }

    pub fn reflect_date(
        &self,
        control: &crate::dates::DateControl,
        with_time: bool,
        get: fn(&U) -> slint::SharedString,
    ) {
        let control = control.clone();
        self.reflections.borrow_mut().push(reflect_changed(get, move |value| {
            let value = crate::dates::CivilDateTime::parse_iso(value.as_str(), with_time)?;
            if value != control.value()? {
                control.set_value(value)?;
            }
            Ok(())
        }));
    }
    pub fn sensitive(&self, node: &Node, condition: Condition<U>) {
        self.conditions.borrow_mut().push((node.clone(), condition));
    }
    pub fn field(&self, title: &str, control: &Node) -> Node {
        let label = self.label(title);
        label.minimum_width(super::calibration::FIELD_LABEL_MIN_WIDTH);
        Node::field(label, control.clone())
    }
    pub fn section(&self, title: &str) -> (Node, Node) {
        let frame = self.remember(Control::frame(&*self.window.borrow(), title));
        let inner = Node::column(6.);
        (Node::group(frame, inner.clone()), inner)
    }
    pub fn control(&self, id: &str) -> Result<Node> {
        self.nodes
            .borrow()
            .get(id)
            .cloned()
            .ok_or_else(|| format!("Missing native control: {id}").into())
    }
    pub fn controls(&self) -> Vec<(&'static str, Node)> {
        self.nodes
            .borrow()
            .iter()
            .map(|(id, node)| (*id, node.clone()))
            .collect()
    }
    pub fn sync(&self, ui: &U, enabled: bool) -> Result<()> {
        for reflect in self.reflections.borrow().iter() {
            reflect(ui)?;
        }
        for (_, node, _) in self.events.borrow().iter() {
            // Conditional controls must receive their final state once. Enabling
            // then disabling them on every pass generates native focus/paint work.
            if !self
                .conditions
                .borrow()
                .iter()
                .any(|(conditional, _)| conditional.same_node(node))
            {
                node.set_sensitive(enabled)?;
            }
        }
        for (node, condition) in self.conditions.borrow().iter() {
            node.set_sensitive(enabled && condition(ui))?;
        }
        Ok(())
    }
    pub fn handle(&self, ui: &U, id: &str) -> Result<()> {
        let events = self.events.borrow();
        if let Some((_, node, handler)) = events.iter().find(|(name, _, _)| *name == id)
            && node.control()?.borrow().is_enabled()?
        {
            handler(ui, node)?;
        }
        Ok(())
    }
    // The host drops the entire wait scope before mutating controls. Holding these
    // read guards keeps borrowed native futures valid; no handler runs in this scope.
    #[allow(clippy::await_holding_refcell_ref)]
    pub async fn wait_event(&self) -> &'static str {
        #[cfg(windows)]
        {
            let notifications = self.notifications.borrow();
            if let Some(events) = notifications.as_ref() {
                events.next().await
            } else {
                std::future::pending().await
            }
        }
        #[cfg(not(windows))]
        {
            let entries = self.events.borrow();
            let handles = entries
                .iter()
                .filter_map(|(id, node, _)| node.control().ok().map(|c| (*id, c)))
                .collect::<Vec<_>>();
            let guards = handles
                .iter()
                .map(|(id, c)| (*id, c.borrow()))
                .collect::<Vec<_>>();
            let futures = guards
                .iter()
                .map(|(id, c)| {
                    async move {
                        c.wait_event().await;
                        *id
                    }
                    .boxed_local()
                })
                .collect::<Vec<_>>();
            if futures.is_empty() {
                std::future::pending().await
            } else {
                select_all(futures).await.0
            }
        }
    }
}

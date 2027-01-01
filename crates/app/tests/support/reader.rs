//! Screen-reader input shared by the app and Sound Lab tests.

use eframe::egui;
use egui_kittest::kittest::NodeT as _;

/// A click addressed to the control as it was before the window changed.
pub(crate) fn delayed_click(node: egui_kittest::Node<'_>) -> egui::Event {
    let (target_node, target_tree) = node.accesskit_node().locate();
    egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Click,
        target_node,
        target_tree,
        data: None,
    })
}

/// Capture the target before the layout or document changes.
pub(crate) fn delayed_value(node: egui_kittest::Node<'_>, value: f64) -> egui::Event {
    use egui::accesskit::{Action, ActionData, ActionRequest};
    let (target_node, target_tree) = node.accesskit_node().locate();
    egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::SetValue,
        target_node,
        target_tree,
        data: Some(ActionData::NumericValue(value)),
    })
}

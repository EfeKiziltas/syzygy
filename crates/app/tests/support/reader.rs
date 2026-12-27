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

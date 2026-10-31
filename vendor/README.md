# Vendored crates

- `egui-snarl/`: egui-snarl 0.7.1 (MIT or Apache-2.0, see its LICENSE files), unchanged except
  three functions in `src/ui/state.rs`: `Snarl::set_selected_nodes_at` (the Nodes workspace's
  Ctrl+A selects every node; the crate keeps its selection type private), and `Snarl::view_at` /
  `Snarl::set_view_at` (middle-drag pan, Fit and the minimap move the view). The example and its dev-dependencies are
  left out. Used through `[patch.crates-io]` in the root `Cargo.toml`.

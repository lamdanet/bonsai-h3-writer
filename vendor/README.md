# Vendored crates

- `egui-snarl/`: egui-snarl 0.7.1 (MIT or Apache-2.0, see its LICENSE files), unchanged except
  `Snarl::set_selected_nodes_at` in `src/ui/state.rs` (the Nodes workspace's Ctrl+A selects every
  node; the crate keeps its selection type private). The example and its dev-dependencies are
  left out. Used through `[patch.crates-io]` in the root `Cargo.toml`.

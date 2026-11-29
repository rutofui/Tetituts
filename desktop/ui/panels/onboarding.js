// Panel "onboarding": kerangka kosong; diisi workstream pemilik panel.
// Tidak pernah menyentuh global Tauri; semua lewat ctx.
export function mount(root, ctx) {
  void root; void ctx;
  return {
    update(state) { void state; },
    unmount() {},
  };
}

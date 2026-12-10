// Confirm dialog state.
export const confirmState = $state({
  open: false,
  title: 'Konfirmasi',
  message: 'Yakin?',
  okLabel: 'Delete',
  tone: 'danger' as 'danger' | 'primary',
  resolve: null as ((v: boolean) => void) | null,
  set(v: boolean) {
    this.open = false;
    const r = this.resolve;
    this.resolve = null;
    r?.(v);
  },
});
export function showConfirm(
  title: string,
  message: string,
  okLabel = 'Delete',
  { tone = 'danger' as 'danger' | 'primary' } = {},
): Promise<boolean> {
  const { promise, resolve } = Promise.withResolvers<boolean>();
  confirmState.title = title;
  confirmState.message = message;
  confirmState.okLabel = okLabel;
  confirmState.tone = tone;
  confirmState.resolve = resolve;
  confirmState.open = true;
  return promise;
}

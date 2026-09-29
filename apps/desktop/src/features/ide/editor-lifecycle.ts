/** A single ordered lane for host restart, activation, copy and settings changes. */
export class EditorServiceLifecycle {
  private queue = Promise.resolve();
  private revision = 0;
  get generation() { return this.revision; }
  invalidate() { return ++this.revision; }
  enqueue<T>(work: (generation: number) => Promise<T>): Promise<T> {
    const generation = this.invalidate();
    const result = this.queue.then(() => work(generation));
    this.queue = result.then(() => {}, () => {});
    return result;
  }
}
export const editorLifecycle = new EditorServiceLifecycle();

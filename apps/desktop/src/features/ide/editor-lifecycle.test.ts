import { describe, expect, it } from 'vitest';
import { EditorServiceLifecycle } from './editor-lifecycle';
describe('editor service lifecycle', () => {
  it('invalidates replies immediately and serializes copy, package and settings changes', async () => {
    const lane = new EditorServiceLifecycle(), order: string[] = [];
    let finish!: () => void;
    const pending = lane.enqueue(async () => { order.push('stop A'); await new Promise<void>(resolve => { finish = resolve; }); order.push('start A'); });
    await Promise.resolve(); const oldGeneration = lane.generation;
    const next = lane.enqueue(async () => { order.push('stop B'); order.push('start B'); });
    expect(lane.generation).toBeGreaterThan(oldGeneration); expect(order).toEqual(['stop A']);
    finish(); await Promise.all([pending, next]); expect(order).toEqual(['stop A', 'start A', 'stop B', 'start B']);
  });
  it('allows a later explicit change after failure without replaying the failed mutation', async () => {
    const lane = new EditorServiceLifecycle(); let attempts = 0;
    await expect(lane.enqueue(async () => { attempts++; throw Error('stopped'); })).rejects.toThrow('stopped');
    expect(await lane.enqueue(async () => 'next')).toBe('next'); expect(attempts).toBe(1);
  });
});

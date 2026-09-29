import type { EvidenceEvent } from "@codeswitchos/shared";

export type UsageRange = "all" | "30d" | "7d";
export type ActivityDay = { date: string; count: number; inRange: boolean };
const dayMs = 86_400_000;
const dayKey = (timestamp: number) => new Date(timestamp).toISOString().slice(0, 10);

/** Evidence activity only. These records contain no model usage or provider-session totals. */
export function summarizeUsageActivity(events: readonly EvidenceEvent[], range: UsageRange, now: number) {
  const today = Math.floor(now / dayMs) * dayMs;
  const lowerBound = range === "all" ? -Infinity : today - (range === "30d" ? 29 : 6) * dayMs;
  const days = new Map<string, number>();
  const seen = new Set<string>();
  let total = 0;
  for (const event of events) {
    if (event.simulation !== false || !event.id || seen.has(event.id)) continue;
    seen.add(event.id);
    const timestamp = Date.parse(event.timestamp);
    if (!Number.isFinite(timestamp) || timestamp > now || timestamp < lowerBound) continue;
    const date = dayKey(timestamp);
    days.set(date, (days.get(date) ?? 0) + 1);
    total++;
  }
  // Keep a bounded calendar even when the loaded history covers many years.
  const chartStart = range === "all" ? today - 363 * dayMs : lowerBound;
  const gridStart = chartStart - new Date(chartStart).getUTCDay() * dayMs;
  const gridEnd = today + (6 - new Date(today).getUTCDay()) * dayMs;
  const cells: ActivityDay[] = [];
  for (let timestamp = gridStart; timestamp <= gridEnd; timestamp += dayMs) {
    const date = dayKey(timestamp);
    cells.push({ date, count: days.get(date) ?? 0, inRange: timestamp >= chartStart && timestamp <= today });
  }
  return { total, activeDays: days.size, cells, days: [...days].sort(([a], [b]) => a.localeCompare(b)),
    chartStart: dayKey(chartStart), chartEnd: dayKey(today) };
}

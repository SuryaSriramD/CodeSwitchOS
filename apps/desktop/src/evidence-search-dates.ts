import type { EvidenceSearchDates } from "@codeswitchos/shared";
export function validEvidenceDate(value: string): boolean {
  if (!/^[0-9]{4}-[0-9]{2}-[0-9]{2}$/.test(value) || value.startsWith("0000")) return false;
  const date = new Date(`${value}T00:00:00Z`);
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === value;
}
export function validEvidenceDates(dates?: EvidenceSearchDates): boolean {
  if (dates === undefined) return true;
  if (!dates || typeof dates !== "object" || Array.isArray(dates) || Object.keys(dates).some(key => key !== "from" && key !== "through")) return false;
  return (dates.from === null || (typeof dates.from === "string" && validEvidenceDate(dates.from)))
    && (dates.through === null || (typeof dates.through === "string" && validEvidenceDate(dates.through)))
    && (dates.from === null || dates.through === null || dates.from <= dates.through);
}
export function evidenceDateMatches(recordedAt: string, dates?: EvidenceSearchDates): boolean {
  if (!validEvidenceDates(dates)) return false;
  if (!dates || (dates.from === null && dates.through === null)) return true;
  const parsed = new Date(recordedAt);
  if (!Number.isFinite(parsed.getTime())) return false;
  const day = parsed.toISOString().slice(0, 10);
  return (dates.from === null || day >= dates.from) && (dates.through === null || day <= dates.through);
}

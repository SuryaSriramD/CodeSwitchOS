import { describe, expect, it } from "vitest";
import { evidenceDateMatches, validEvidenceDate, validEvidenceDates } from "./evidence-search-dates";
describe("native evidence UTC date bounds", () => {
  it("accepts actual calendar dates and refuses normalization or injection", () => {
    expect(validEvidenceDate("2024-02-29")).toBe(true);
    for (const date of ["2026-02-29", "2026-2-01", "0000-01-01", "2026-10-12Z", "2026-10-12 OR 1=1"]) expect(validEvidenceDate(date)).toBe(false);
    expect(validEvidenceDates({from:"2026-10-13",through:"2026-10-12"})).toBe(false);
  });
  it("filters both inclusive boundaries using UTC rather than timestamp prefix", () => {
    const dates={from:"2026-10-12",through:"2026-10-12"};
    expect(evidenceDateMatches("2026-10-13T01:00:00+02:00",dates)).toBe(true);
    expect(evidenceDateMatches("2026-10-12T23:59:59.999Z",dates)).toBe(true);
    expect(evidenceDateMatches("2026-10-12T01:00:00+02:00",dates)).toBe(false);
    expect(evidenceDateMatches("unknown",dates)).toBe(false);
    expect(validEvidenceDates(undefined)).toBe(true);
  });
});

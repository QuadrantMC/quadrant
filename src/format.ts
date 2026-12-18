/** @format */

import quadrantLocale from "./i18n";

interface SizeUnit {
  /** An `Intl.NumberFormat` unit identifier. */
  unit: string;
  bytes: number;
}

const SIZE_UNITS: SizeUnit[] = [
  { unit: "byte", bytes: 1 },
  { unit: "kilobyte", bytes: 1024 },
  { unit: "megabyte", bytes: 1024 ** 2 },
  { unit: "gigabyte", bytes: 1024 ** 3 },
];

// Building an `Intl` formatter is expensive and every row needs one, so they
// are kept per locale — the language can change while the app runs.
const sizeFormatters = new Map<string, Intl.NumberFormat>();
const dateFormatters = new Map<string, Intl.DateTimeFormat>();

function cached<T>(cache: Map<string, T>, key: string, build: () => T): T {
  const hit = cache.get(key);
  if (hit !== undefined) {
    return hit;
  }
  const built = build();
  cache.set(key, built);
  return built;
}

/** A byte count in the largest unit it fills, in the app's language. */
export function formatSize(bytes: number): string {
  let chosen = SIZE_UNITS[0];
  for (const candidate of SIZE_UNITS) {
    if (bytes >= candidate.bytes) {
      chosen = candidate;
    }
  }
  const locale = quadrantLocale.language;
  const formatter = cached(
    sizeFormatters,
    `${locale}|${chosen.unit}`,
    () =>
      new Intl.NumberFormat(locale, {
        style: "unit",
        unit: chosen.unit,
        unitDisplay: "narrow",
        maximumFractionDigits: 1,
      }),
  );
  return formatter.format(bytes / chosen.bytes);
}

/** A short local date and time for a unix time in milliseconds. */
export function formatDate(modified: number): string {
  const locale = quadrantLocale.language;
  const formatter = cached(
    dateFormatters,
    locale,
    () =>
      new Intl.DateTimeFormat(locale, {
        day: "2-digit",
        month: "2-digit",
        year: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      }),
  );
  return formatter.format(new Date(modified));
}

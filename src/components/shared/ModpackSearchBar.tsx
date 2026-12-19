/** @format */

import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { MdClose, MdSearch } from "react-icons/md";
import Button from "../core/Button";

export interface ModpackSearchBarProps {
  value: string;
  onChange: (value: string) => void;
  /** Shown when a non-empty query is actively filtering loaded mods. */
  matchCount?: { shown: number; total: number };
  className?: string;
}

export function ModpackSearchBar({
  value,
  onChange,
  matchCount,
  className = "",
}: ModpackSearchBarProps) {
  const { t } = useTranslation();
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        (event.ctrlKey || event.metaKey) &&
        !event.altKey &&
        event.key.toLowerCase() === "f" &&
        // A page stays mounted, hidden, under the subpage opened from it.
        !inputRef.current?.closest(".hidden")
      ) {
        event.preventDefault();
        inputRef.current?.focus();
        inputRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const hasQuery = value.trim().length > 0;

  return (
    <div className={`flex flex-wrap items-center gap-3 ${className}`}>
      <div className="relative flex flex-1 min-w-60 items-center">
        <MdSearch
          aria-hidden="true"
          className="pointer-events-none absolute left-3.5 size-4 text-slate-400"
        />
        <input
          ref={inputRef}
          type="text"
          role="searchbox"
          aria-label={t("searchModsInModpack")}
          placeholder={t("searchModsInModpack")}
          autoComplete="off"
          value={value}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && value.length > 0) {
              event.preventDefault();
              event.stopPropagation();
              onChange("");
            }
          }}
          className="h-10 w-full rounded-full border-none bg-slate-700 pl-10 pr-10 text-sm font-bold text-slate-100 placeholder:font-normal placeholder:text-slate-400 outline-none transition-colors hover:bg-slate-600/80 focus:bg-slate-600 focus:shadow-[0_0_0_2px_var(--color-blue-600)]"
        />
        {value.length > 0 && (
          <button
            type="button"
            onClick={() => {
              onChange("");
              inputRef.current?.focus();
            }}
            aria-label={t("clearSearch")}
            title={t("clearSearch")}
            className="absolute right-2 flex size-7 items-center justify-center rounded-full text-slate-400 transition-colors hover:bg-slate-600 hover:text-slate-100"
          >
            <MdClose aria-hidden="true" className="size-4" />
          </button>
        )}
      </div>
      {hasQuery && matchCount && (
        <p
          aria-live="polite"
          className="shrink-0 text-sm font-bold text-slate-400 tabular-nums"
        >
          {t("modSearchCount", {
            shown: matchCount.shown,
            total: matchCount.total,
          })}
        </p>
      )}
    </div>
  );
}

export interface ModpackEmptySearchProps {
  query: string;
  onClear: () => void;
  className?: string;
}

export function ModpackEmptySearch({
  query,
  onClear,
  className = "",
}: ModpackEmptySearchProps) {
  const { t } = useTranslation();
  return (
    <div
      className={`flex flex-col items-center justify-center rounded-4xl bg-slate-800 px-5 py-12 text-center text-slate-400 ${className}`}
    >
      <MdSearch aria-hidden="true" className="size-12 text-slate-600" />
      <p className="mt-4 text-base font-extrabold text-slate-300">
        {t("noMatchingMods", { query: query.trim() })}
      </p>
      <Button
        onClick={onClear}
        className="mt-4 bg-slate-700 px-5 text-sm font-extrabold text-slate-50 hover:bg-slate-600"
      >
        {t("clearSearch")}
      </Button>
    </div>
  );
}

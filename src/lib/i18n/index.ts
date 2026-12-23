import { writable, derived } from "svelte/store";
import { zhTW, type Messages } from "./zh-TW";
import { en } from "./en";

export type Locale = "zh-TW" | "en";

export const locale = writable<Locale>("zh-TW");

const dicts: Record<Locale, Messages> = { "zh-TW": zhTW, en };

export const t = derived(locale, ($locale) => dicts[$locale]);

export function fmt(template: string, vars: Record<string, string | number>): string {
  return template.replace(/\{(\w+)\}/g, (_, k) => String(vars[k] ?? `{${k}}`));
}

/**
 * 主題系統（參考 FileMgrA）：12 個主題選項，system 跟隨系統深淺。
 * 配色變數在 src/app.css 以 :root[data-theme="..."] 定義；
 * 這裡只放 id 清單、深淺判定、解析與設定值淨化（純函式，可測）。
 */
export type ThemeId =
  | "system"
  | "light"
  | "dark"
  | "midnight"
  | "forest"
  | "nord"
  | "sepia"
  | "sakura"
  | "ocean"
  | "lavender"
  | "amoled"
  | "sunset";

export const THEME_IDS: ThemeId[] = [
  "system",
  "light",
  "dark",
  "midnight",
  "forest",
  "nord",
  "sepia",
  "sakura",
  "ocean",
  "lavender",
  "amoled",
  "sunset",
];

/** 實際套用到 data-theme 的值（system 解析成 light/dark）。 */
export type ResolvedTheme = Exclude<ThemeId, "system">;

const DARK_THEMES: ReadonlySet<ResolvedTheme> = new Set([
  "dark",
  "midnight",
  "forest",
  "ocean",
  "amoled",
  "sunset",
]);

export function isDarkTheme(theme: ResolvedTheme): boolean {
  return DARK_THEMES.has(theme);
}

/** 舊設定（system/light/dark）原樣保留；未知值回 system。 */
export function sanitizeTheme(value: unknown): ThemeId {
  return typeof value === "string" && (THEME_IDS as string[]).includes(value)
    ? (value as ThemeId)
    : "system";
}

export function resolveTheme(theme: ThemeId, systemDark: boolean): ResolvedTheme {
  if (theme !== "system") return theme;
  return systemDark ? "dark" : "light";
}

/** 設定頁主題卡預覽色（同 FileMgrA SettingsDialog 的 swatch 值）。 */
export interface ThemeSwatch {
  id: ThemeId;
  bg: string;
  panel: string;
  border: string;
  text: string;
  accent: string;
}

export const THEME_SWATCHES: ThemeSwatch[] = [
  { id: "system", bg: "linear-gradient(135deg, #f6f7f9 0 50%, #15181e 50% 100%)", panel: "#ffffff", border: "#cfd6e2", text: "#1a2231", accent: "#2f6fec" },
  { id: "light", bg: "#f6f7f9", panel: "#ffffff", border: "#dfe4eb", text: "#1a2231", accent: "#2f6fec" },
  { id: "dark", bg: "#15181e", panel: "#1b1f27", border: "#2b323e", text: "#e7ebf2", accent: "#6f9dff" },
  { id: "midnight", bg: "#0b1020", panel: "#111830", border: "#1f2b48", text: "#e6edff", accent: "#6ea8ff" },
  { id: "forest", bg: "#0f1713", panel: "#14201a", border: "#24372c", text: "#e3f0e8", accent: "#5fcb8a" },
  { id: "nord", bg: "#eef1f5", panel: "#fafbfd", border: "#d2dae5", text: "#23303f", accent: "#3d7ea6" },
  { id: "sepia", bg: "#f7f2e7", panel: "#fffdf7", border: "#e0d5bf", text: "#3b3323", accent: "#b0661f" },
  { id: "sakura", bg: "#fdf3f6", panel: "#ffffff", border: "#f2d7e0", text: "#3d2430", accent: "#d14d7e" },
  { id: "ocean", bg: "#06202b", panel: "#0a2b3a", border: "#14404f", text: "#e2f4f8", accent: "#2ec4d8" },
  { id: "lavender", bg: "#f4f1fb", panel: "#ffffff", border: "#e0d6f2", text: "#2e2445", accent: "#7c4dd6" },
  { id: "amoled", bg: "#000000", panel: "#0a0a0c", border: "#1e1e24", text: "#f2f4f8", accent: "#4da3ff" },
  { id: "sunset", bg: "#1d1220", panel: "#281830", border: "#3a2544", text: "#fbeee6", accent: "#ff8a4d" },
];

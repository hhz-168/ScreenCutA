// 把 Excalidraw 字型資產複製到 static/excalidraw-assets/fonts，
// 讓編輯器完全離線運作（不連 CDN）。app.html 會設定
// window.EXCALIDRAW_ASSET_PATH = "/excalidraw-assets/"。
import { cpSync, existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "node_modules/@excalidraw/excalidraw/dist/prod/fonts");
const dest = join(root, "static/excalidraw-assets/fonts");

if (!existsSync(src)) {
  console.warn(`[excalidraw-fonts] 找不到 ${src}，略過（先 pnpm install）`);
  process.exit(0);
}
mkdirSync(dest, { recursive: true });
cpSync(src, dest, { recursive: true });
console.log(`[excalidraw-fonts] ${src} -> ${dest}`);

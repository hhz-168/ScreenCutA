// 把 Excalidraw 字型資產複製到 static/excalidraw-assets/fonts，
// 讓編輯器完全離線運作（不連 CDN）。app.html 會設定
// window.EXCALIDRAW_ASSET_PATH = "/excalidraw-assets/"。
//
// Fail-fast：找不到來源或複製後為空直接 exit 1，讓 build/install 失敗，
// 不要默默產出會回退 CDN 載字型的版本（離線/隱私都破功）。
// 複製前先清掉 dest，避免舊版字型殘留混雜。
import { cpSync, existsSync, mkdirSync, readdirSync, rmSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "node_modules/@excalidraw/excalidraw/dist/prod/fonts");
const dest = join(root, "static/excalidraw-assets/fonts");

function fail(message) {
  console.error(`[excalidraw-fonts] ERROR: ${message}`);
  process.exit(1);
}

function countFiles(dir) {
  let n = 0;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) n += countFiles(full);
    else if (entry.isFile() && statSync(full).size > 0) n++;
  }
  return n;
}

if (!existsSync(src)) {
  fail(`找不到 ${src}（先 pnpm install；或 @excalidraw/excalidraw 版面已變更）`);
}
const srcCount = countFiles(src);
if (srcCount === 0) {
  fail(`${src} 是空的，拒絕產出會回退 CDN 的版本`);
}

rmSync(dest, { recursive: true, force: true });
mkdirSync(dest, { recursive: true });
cpSync(src, dest, { recursive: true });

const destCount = countFiles(dest);
if (destCount !== srcCount) {
  fail(`複製不完整：來源 ${srcCount} 檔、目的 ${destCount} 檔`);
}
console.log(`[excalidraw-fonts] ${src} -> ${dest} (${destCount} files)`);

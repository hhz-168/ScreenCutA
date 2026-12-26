<script lang="ts">
  import "../app.css";
  import { onMount } from "svelte";
  let { children } = $props();

  // 全域擋瀏覽器右鍵選單：app 各處自有功能選單（編輯器/剪輯）；
  // 輸入框保留原生選單（貼上/全選等合理例外）。
  onMount(() => {
    const onContextMenu = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target?.isContentEditable) {
        return;
      }
      e.preventDefault();
    };
    window.addEventListener("contextmenu", onContextMenu);
    return () => window.removeEventListener("contextmenu", onContextMenu);
  });
</script>

{@render children()}

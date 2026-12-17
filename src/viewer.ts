import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { element } from "./shared";

interface ViewerImagePayload {
  relPath: string;
  title: string;
}

export async function startViewer(root: HTMLElement) {
  const win = getCurrentWindow();
  const params = new URLSearchParams(location.search);
  let currentPath = params.get("path") || "";
  let currentTitle = params.get("title") || "图片预览";
  let originalSize = false;
  let loadSeq = 0;

  root.innerHTML = `
    <header class="viewer-bar">
      <strong id="viewer-title" class="viewer-title"></strong>
      <div class="viewer-actions">
        <button type="button" id="viewer-zoom">原始尺寸</button>
        <button type="button" id="viewer-external">系统打开</button>
        <button type="button" id="viewer-close">关闭</button>
      </div>
    </header>
    <main id="viewer-stage" class="viewer-stage">
      <p id="viewer-status" class="viewer-status">正在加载图片…</p>
      <img id="viewer-img" alt="便签图片预览" hidden />
    </main>
  `;

  const titleEl = element("viewer-title");
  const zoomBtn = element<HTMLButtonElement>("viewer-zoom");
  const externalBtn = element<HTMLButtonElement>("viewer-external");
  const closeBtn = element<HTMLButtonElement>("viewer-close");
  const stageEl = element("viewer-stage");
  const statusEl = element("viewer-status");
  const imgEl = element<HTMLImageElement>("viewer-img");

  function syncZoom() {
    stageEl.classList.toggle("is-actual", originalSize);
    zoomBtn.textContent = originalSize ? "适应窗口" : "原始尺寸";
  }

  async function loadImage(relPath: string, title: string) {
    currentPath = relPath;
    currentTitle = title || "图片预览";
    titleEl.textContent = currentTitle;
    void win.setTitle(`FloatNote · ${currentTitle}`).catch(() => {});

    const seq = ++loadSeq;
    imgEl.hidden = true;
    imgEl.removeAttribute("src");
    statusEl.hidden = false;
    statusEl.textContent = "正在加载图片…";

    if (!relPath) {
      statusEl.textContent = "未指定图片路径";
      return;
    }

    try {
      const dataUrl = await invoke<string>("read_note_image", { relPath });
      if (seq !== loadSeq) return;
      imgEl.onload = () => {
        if (seq !== loadSeq) return;
        statusEl.hidden = true;
        imgEl.hidden = false;
        titleEl.textContent = `${currentTitle}（${imgEl.naturalWidth}×${imgEl.naturalHeight}）`;
      };
      imgEl.onerror = () => {
        if (seq !== loadSeq) return;
        imgEl.hidden = true;
        statusEl.hidden = false;
        statusEl.textContent = "图片解码失败";
      };
      imgEl.src = dataUrl;
    } catch (error) {
      if (seq !== loadSeq) return;
      statusEl.textContent = `加载失败：${String(error)}`;
    }
  }

  zoomBtn.onclick = () => {
    originalSize = !originalSize;
    syncZoom();
  };
  imgEl.onclick = () => {
    originalSize = !originalSize;
    syncZoom();
  };
  externalBtn.onclick = () => {
    if (!currentPath) return;
    void invoke("open_note_image_external", { relPath: currentPath }).catch(error => {
      statusEl.hidden = false;
      statusEl.textContent = `打开失败：${String(error)}`;
    });
  };
  closeBtn.onclick = () => {
    void win.close().catch(() => {});
  };
  window.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      event.preventDefault();
      void win.close().catch(() => {});
    }
  });

  await win.listen<ViewerImagePayload>("viewer-image", ({ payload }) => {
    originalSize = false;
    syncZoom();
    void loadImage(payload.relPath, payload.title);
  });

  syncZoom();
  await loadImage(currentPath, currentTitle);
}

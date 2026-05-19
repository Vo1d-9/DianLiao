const APP_WINDOW_TITLE = "Goal Chat Agent";

const state = {
  lastConversation: null,
  lastReplies: [],
  selectedReplyId: null,
  lastObservedTargetWindow: null,
};

const refs = {
  form: document.querySelector("#goal-form"),
  generateButton: document.querySelector("#capture-generate-button"),
  rewriteButton: document.querySelector("#rewrite-button"),
  rewriteInstruction: document.querySelector("#rewrite-instruction"),
  windowTitle: document.querySelector("#window-title"),
  windowMeta: document.querySelector("#window-meta"),
  captureBadge: document.querySelector("#capture-badge"),
  conversationPreview: document.querySelector("#conversation-preview"),
  historyMeta: document.querySelector("#history-meta"),
  generationMeta: document.querySelector("#generation-meta"),
  replyList: document.querySelector("#reply-list"),
  sessionList: document.querySelector("#session-list"),
  refreshSessionButton: document.querySelector("#refresh-session-button"),
};

function getInvoke() {
  const tauriInvoke = window.__TAURI__?.core?.invoke;
  if (typeof tauriInvoke === "function") {
    return tauriInvoke;
  }

  const internalInvoke = window.__TAURI_INTERNALS__?.invoke;
  if (typeof internalInvoke === "function") {
    return internalInvoke;
  }

  throw new Error("Tauri runtime not available. Please launch the app with `npm run tauri dev`.");
}

async function invoke(command, payload) {
  return getInvoke()(command, payload);
}

function isAssistantWindow(activeWindow) {
  return Boolean(activeWindow) && activeWindow.title === APP_WINDOW_TITLE;
}

function setBusy(isBusy, label) {
  refs.generateButton.disabled = isBusy;
  refs.captureBadge.textContent = label;
  refs.captureBadge.className = `badge ${isBusy ? "badge-busy" : "badge-idle"}`;
}

function resetFailureState() {
  refs.captureBadge.className = "badge badge-idle";
}

function readGoalCard() {
  const formData = new FormData(refs.form);
  return {
    id: "default-goal-card",
    goal: formData.get("goal")?.toString().trim() ?? "",
    user_role: formData.get("userRole")?.toString().trim() ?? "",
    other_role: formData.get("otherRole")?.toString().trim() ?? "",
    relationship: formData.get("relationship")?.toString().trim() ?? "",
    tone: formData.get("tone")?.toString().trim() ?? "",
    constraints: formData.get("constraints")?.toString().trim() ?? "",
    success_strategy: formData.get("successStrategy")?.toString().trim() ?? "",
  };
}

function renderWindowInfo(conversation) {
  refs.windowTitle.textContent = conversation.window_title || "未知窗口";
  refs.windowMeta.textContent = `${conversation.app_name} · ${conversation.capture_method} · 置信度 ${Math.round(conversation.confidence * 100)}%`;
  refs.historyMeta.textContent = `${conversation.messages.length} 条消息`;
}

function renderConversation(conversation) {
  const lines = conversation.messages.map((message) => {
    const role = message.speaker === "self" ? "我" : message.speaker === "other" ? "对方" : "未知";
    const confidence = Math.round(message.source_confidence * 100);
    return `[${message.order}] ${role} (${confidence}%): ${message.text}`;
  });
  refs.conversationPreview.textContent = lines.join("\n");
}

function renderReplies(replies) {
  refs.replyList.innerHTML = "";

  if (!replies.length) {
    refs.replyList.innerHTML = `<p class="empty-state">暂无回复候选。</p>`;
    refs.rewriteButton.disabled = true;
    return;
  }

  for (const reply of replies) {
    const article = document.createElement("article");
    article.className = "reply-card";
    if (reply.id === state.selectedReplyId) {
      article.classList.add("selected");
    }

    article.innerHTML = `
      <header>
        <div class="reply-topline">
          <span class="confidence">置信度 ${Math.round(reply.confidence * 100)}%</span>
          <span class="tags">${reply.style_tags.join(" · ")}</span>
        </div>
      </header>
      <p class="reply-text"></p>
      <p class="reply-rationale"></p>
      <button class="ghost small">选中这条</button>
    `;

    article.querySelector(".reply-text").textContent = reply.text;
    article.querySelector(".reply-rationale").textContent = reply.rationale;
    article.querySelector("button").addEventListener("click", async () => {
      state.selectedReplyId = reply.id;
      renderReplies(state.lastReplies);
      await storeSelection(reply);
    });

    refs.replyList.appendChild(article);
  }

  refs.rewriteButton.disabled = !state.selectedReplyId;
}

async function storeSelection(reply) {
  if (!state.lastConversation) {
    return;
  }

  await invoke("store_session_memory", {
    sessionKey: state.lastConversation.session_key,
    capturedConversation: state.lastConversation,
    selectedReply: reply,
  });
}

async function refreshSessions() {
  const sessions = await invoke("load_recent_sessions");
  refs.sessionList.innerHTML = "";

  if (!sessions.length) {
    refs.sessionList.innerHTML = `<p class="empty-state">暂无历史缓存。</p>`;
    return;
  }

  for (const session of sessions) {
    const div = document.createElement("div");
    div.className = "session-item";
    div.innerHTML = `
      <strong>${session.session_key}</strong>
      <span>${session.app_name}</span>
      <span>${session.message_count} 条消息</span>
      <span>${session.last_updated_at}</span>
    `;
    refs.sessionList.appendChild(div);
  }
}

async function resolveTargetWindow() {
  const activeWindow = await invoke("detect_active_window");

  if (!isAssistantWindow(activeWindow)) {
    state.lastObservedTargetWindow = activeWindow;
    return activeWindow;
  }

  if (state.lastObservedTargetWindow) {
    return state.lastObservedTargetWindow;
  }

  throw new Error("未找到聊天窗口。请先切到目标聊天窗口，再点击助手生成。");
}

async function detectAndGenerate() {
  const goalCard = readGoalCard();

  if (!goalCard.goal || !goalCard.user_role || !goalCard.other_role) {
    refs.generationMeta.textContent = "请先填写目标、我的身份、对方身份。";
    return;
  }

  setBusy(true, "抓取中");
  refs.generationMeta.textContent = "正在读取聊天窗口...";
  refs.conversationPreview.textContent = "正在抓取聊天内容...";

  try {
    const targetWindow = await resolveTargetWindow();
    const conversation = await invoke("capture_conversation", { activeWindow: targetWindow });
    const replies = await invoke("generate_replies", {
      goalCard,
      capturedConversation: conversation,
    });

    state.lastConversation = conversation;
    state.lastReplies = replies;
    state.selectedReplyId = replies[0]?.id ?? null;

    renderWindowInfo(conversation);
    renderConversation(conversation);
    renderReplies(replies);

    refs.generationMeta.textContent = `已生成 ${replies.length} 条候选回复`;
    setBusy(false, conversation.capture_method === "ocr" ? "OCR 降级" : "已完成");

    if (state.selectedReplyId) {
      await storeSelection(replies[0]);
    }

    await refreshSessions();
  } catch (error) {
    console.error(error);
    const message = error?.message ?? error?.toString?.() ?? "抓取或生成失败";
    refs.generationMeta.textContent = message;
    refs.conversationPreview.textContent = `抓取失败\n\n${message}`;
    refs.replyList.innerHTML = `<p class="empty-state">未生成回复候选。</p>`;
    refs.captureBadge.textContent = "失败";
    refs.captureBadge.className = "badge badge-error";
  } finally {
    refs.generateButton.disabled = false;
  }
}

async function refreshActiveWindowPreview() {
  try {
    const activeWindow = await invoke("detect_active_window");
    if (!isAssistantWindow(activeWindow)) {
      state.lastObservedTargetWindow = activeWindow;
      refs.windowTitle.textContent = activeWindow.title || "未知窗口";
      refs.windowMeta.textContent = `${activeWindow.app_name} · PID ${activeWindow.process_id}`;
      return;
    }

    if (state.lastObservedTargetWindow) {
      refs.windowTitle.textContent = state.lastObservedTargetWindow.title || "未知窗口";
      refs.windowMeta.textContent = `${state.lastObservedTargetWindow.app_name} · 已缓存目标窗口`;
      return;
    }

    refs.windowTitle.textContent = "未检测";
    refs.windowMeta.textContent = "请先切到目标聊天窗口";
  } catch (error) {
    refs.windowMeta.textContent = error?.message ?? error?.toString?.() ?? "无法检测前台窗口";
  }
}

async function rewriteSelectedReply() {
  const instruction = refs.rewriteInstruction.value.trim();
  if (!state.selectedReplyId || !instruction) {
    return;
  }

  refs.generationMeta.textContent = "正在重写...";

  try {
    const rewritten = await invoke("rewrite_reply", {
      candidateId: state.selectedReplyId,
      instruction,
      replies: state.lastReplies,
    });

    state.lastReplies = state.lastReplies.map((reply) =>
      reply.id === rewritten.id ? rewritten : reply,
    );
    renderReplies(state.lastReplies);
    refs.generationMeta.textContent = "重写完成";
  } catch (error) {
    refs.generationMeta.textContent = error?.message ?? error?.toString?.() ?? "重写失败";
  }
}

refs.generateButton.addEventListener("click", () => {
  resetFailureState();
  detectAndGenerate();
});
refs.rewriteButton.addEventListener("click", rewriteSelectedReply);
refs.refreshSessionButton.addEventListener("click", refreshSessions);

refreshSessions().catch((error) => {
  refs.sessionList.innerHTML = `<p class="empty-state">${error?.message ?? error}</p>`;
});

refreshActiveWindowPreview();
setInterval(refreshActiveWindowPreview, 2500);

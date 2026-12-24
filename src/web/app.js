const $ = (selector) => document.querySelector(selector);
let staff = [];
let workflowSteps = [];
let currentProject = localStorage.getItem("writing-studio-project") || "main";
let currentChapter = "";
let editorDirty = false;
let generatedText = "";
let storageItems = [];

function isAdultAge(age) {
  const years = Number.parseInt(String(age).replace(/\D/g, ""), 10);
  return Number.isFinite(years) && years >= 18;
}

function updatePurposeHint() {
  const agent = staff.find((person) => person.name === $("#quick-role").value);
  const r18Option = $('#generation-purpose option[value="r18"]');
  const eligible = Boolean(agent && isAdultAge(agent.age));
  r18Option.disabled = !eligible;
  if (!eligible && $("#generation-purpose").value === "r18") {
    $("#generation-purpose").value = "general";
  }
  $("#purpose-hint").textContent = eligible
    ? "R18 僅限成年工作人員負責；涉及親密情節的角色也必須明確為成年人。"
    : "目前執行角色未設定為成年人，只能使用一般生成目的。";
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function resetChapterEditor() {
  currentChapter = "";
  editorDirty = false;
  $("#chapter-editor").value = "";
  $("#chapter-editor").disabled = true;
  $("#save-chapter").disabled = true;
  $("#editor-title").textContent = "選取一個章節";
  $("#editor-status").textContent = "選取章節後可在此閱讀與編輯。";
}

function toast(message) {
  const element = $("#toast");
  element.textContent = message;
  element.classList.add("show");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => element.classList.remove("show"), 2800);
}

function escapeHtml(value) {
  return String(value).replace(/[&<>"']/g, (character) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"
  })[character]);
}

async function api(path, options = {}) {
  const headers = new Headers(options.headers || {});
  headers.set("X-Project-Id", currentProject);
  const response = await fetch(path, {...options, headers});
  const data = await response.json();
  if (!response.ok) throw new Error(data.message || "請求失敗");
  return data;
}

async function refreshStatus() {
  const data = await api("/api/status");
  $("#chapter-count").textContent = data.chapters;
  $("#word-count").textContent = data.words;
  $("#project-state").textContent = data.manuscript ? "已初始化" : "未初始化";
}

async function refreshProjects() {
  const projects = await api("/api/projects");
  $("#project-select").innerHTML = projects.map((project) =>
    `<option value="${escapeHtml(project.id)}">${escapeHtml(project.name)}</option>`
  ).join("");
  if (!projects.some((project) => project.id === currentProject)) currentProject = "main";
  $("#project-select").value = currentProject;
  $("#project-folder").textContent =
    projects.find((project) => project.id === currentProject)?.folder || "";
}

function renderOwnerOptions(selected = []) {
  $("#step-owners").innerHTML = staff.map((person) => `
    <label class="owner-check">
      <input type="checkbox" value="${escapeHtml(person.name)}" ${selected.includes(person.name) ? "checked" : ""}>
      <span>${escapeHtml(person.name)}<small>${escapeHtml(person.role)}</small></span>
    </label>
  `).join("");
}

async function loadAgents() {
  staff = await api("/api/agents");
  $("#agent-grid").innerHTML = staff.map((person) => `
    <article class="agent-card">
      <button class="remove-button" data-remove-agent="${escapeHtml(person.id)}" aria-label="移除 ${escapeHtml(person.name)}">移除</button>
      <div class="avatar">${escapeHtml([...person.name][0] || "?")}</div>
      <strong>${escapeHtml(person.name)}</strong>
      <small>${escapeHtml(person.age)}・${escapeHtml(person.role)}</small>
      <span class="tag">${escapeHtml(person.tag || "尚未設定專長")}</span>
      <details class="agent-edit">
        <summary>編輯資料</summary>
        <input data-agent-name="${escapeHtml(person.id)}" value="${escapeHtml(person.name)}" aria-label="姓名">
        <input data-agent-role="${escapeHtml(person.id)}" value="${escapeHtml(person.role)}" aria-label="職位">
        <input data-agent-age="${escapeHtml(person.id)}" value="${escapeHtml(person.age)}" aria-label="年齡">
        <input data-agent-tag="${escapeHtml(person.id)}" value="${escapeHtml(person.tag)}" aria-label="專長">
        <button class="secondary save-agent" data-save-agent="${escapeHtml(person.id)}">儲存設定</button>
      </details>
    </article>
  `).join("");
  renderOwnerOptions();
}

function updateQuickRoles() {
  const step = workflowSteps.find((item) => item.id === $("#quick-step").value)
    || workflowSteps[0];
  if (!step) {
    $("#quick-role").innerHTML = '<option value="">請先新增流程階段</option>';
    $("#generation-context").textContent = "新增流程階段並指派工作人員後，即可開始生成。";
    return;
  }
  const owners = staff.filter((person) => step.owners.includes(person.name));
  $("#quick-role").innerHTML = owners.length
    ? owners.map((person) =>
      `<option value="${escapeHtml(person.name)}">${escapeHtml(person.name)} · ${escapeHtml(person.role)}</option>`
    ).join("")
    : '<option value="">此階段尚未指派工作人員</option>';
  updatePurposeHint();
  $("#generation-context").textContent = owners.length
    ? `本次會執行「${step.name}」，並由 ${owners.map((person) => person.name).join("、")} 的職責共同提供流程脈絡；生成稿會記入此專案流程紀錄。`
    : `「${step.name}」尚未指派人員。請先到「寫作流程」編輯階段並指派工作人員。`;
}

async function loadWorkflow() {
  workflowSteps = await api("/api/workflow");
  const preferred = localStorage.getItem(`writing-studio-step:${currentProject}`);
  $("#quick-step").innerHTML = workflowSteps.length
    ? workflowSteps.map((step) =>
      `<option value="${escapeHtml(step.id)}">${escapeHtml(step.name)}</option>`
    ).join("")
    : '<option value="">尚無流程階段</option>';
  if (workflowSteps.some((step) => step.id === preferred)) {
    $("#quick-step").value = preferred;
  }
  updateQuickRoles();
  $("#workflow-list").innerHTML = workflowSteps.map((step, index) => `
    <article class="workflow-item">
      <span>${index + 1}</span>
      <div>
        <strong>${escapeHtml(step.name)}</strong>
        <small>${step.owners.map(escapeHtml).join("、") || "尚未指派工作人員"}</small>
        <details class="step-edit">
          <summary>調整階段／指派</summary>
          <input data-step-name="${escapeHtml(step.id)}" value="${escapeHtml(step.name)}" aria-label="階段名稱">
          <div class="step-owner-options">
            ${staff.map((person) => `
              <label class="owner-check">
                <input type="checkbox" data-step-owner="${escapeHtml(step.id)}" value="${escapeHtml(person.name)}" ${step.owners.includes(person.name) ? "checked" : ""}>
                <span>${escapeHtml(person.name)}<small>${escapeHtml(person.role)}</small></span>
              </label>
            `).join("")}
          </div>
          <button class="secondary save-step" data-save-step="${escapeHtml(step.id)}">儲存變更</button>
        </details>
      </div>
      <button class="remove-button" data-remove-step="${escapeHtml(step.id)}" aria-label="移除 ${escapeHtml(step.name)}">移除</button>
    </article>
  `).join("");
}

async function loadModels() {
  const models = await api("/api/models");
  const select = $("#model-path-full");
  const preferred = localStorage.getItem(`writing-studio-model:${currentProject}`);
  const typedPath = localStorage.getItem(`writing-studio-model-path:${currentProject}`);
  select.innerHTML = `<option value="">選擇已上傳模型</option>` + models.map((model) =>
    `<option value="${escapeHtml(model.path)}">${escapeHtml(model.name)}</option>`
  ).join("");
  if (models.some((model) => model.path === preferred)) select.value = preferred;
  $("#model-path").value = typedPath || select.value || "";
}

async function loadChapters() {
  const chapters = await api("/api/chapters");
  $("#chapter-list").innerHTML = chapters.length
    ? chapters.map((chapter) => `
      <button class="chapter-link ${chapter.filename === currentChapter ? "active" : ""}"
        data-chapter="${escapeHtml(chapter.filename)}">
        <span>${escapeHtml(chapter.title)}</span>
        <small>${chapter.words} 字</small>
      </button>
    `).join("")
    : '<small class="empty-chapters">還沒有章節</small>';
  if (currentChapter && !chapters.some((chapter) => chapter.filename === currentChapter)) {
    resetChapterEditor();
  }
}

async function openChapter(filename) {
  if (editorDirty && !confirm("目前章節有未儲存修改。捨棄修改並開啟其他章節？")) return;
  const chapter = await api(`/api/chapters/${encodeURIComponent(filename)}`);
  currentChapter = chapter.filename;
  $("#editor-title").textContent = chapter.title;
  $("#chapter-editor").value = chapter.content;
  $("#chapter-editor").disabled = false;
  $("#save-chapter").disabled = false;
  $("#editor-status").textContent = "已載入章節；編輯後按「儲存修改」。生成時會參考目前編輯器中的正文。";
  editorDirty = false;
  $("#insert-generation").disabled = !generatedText;
  await loadChapters();
}

function renderStorage() {
  const search = $("#storage-search").value.trim().toLocaleLowerCase();
  const visible = storageItems.filter((item) =>
    `${item.name} ${item.category} ${item.path} ${item.kind}`
      .toLocaleLowerCase()
      .includes(search)
  );
  const totalBytes = storageItems.reduce((sum, item) => sum + item.size, 0);
  const modelCount = storageItems.filter((item) => item.kind === "GGUF 模型").length;
  $("#storage-summary").textContent =
    `共 ${storageItems.length} 個保存項目・${formatBytes(totalBytes)}；GGUF 模型 ${modelCount} 個。資料只列出目前選取的專案資料夾。`;
  $("#storage-list").innerHTML = visible.length
    ? visible.map((item) => `
      <article class="storage-item">
        <div class="storage-icon">${item.kind === "GGUF 模型" ? "AI" : item.kind === "Markdown 文件" ? "文" : "設"}</div>
        <div class="storage-info">
          <strong>${escapeHtml(item.name)}</strong>
          <small>${escapeHtml(item.category)} · ${escapeHtml(item.kind)}</small>
          <code>${escapeHtml(item.path)}</code>
        </div>
        <span class="storage-size">${formatBytes(item.size)}</span>
      </article>
    `).join("")
    : '<p class="empty-chapters">沒有符合的保存項目。</p>';
}

async function loadStorage() {
  storageItems = await api("/api/storage");
  renderStorage();
}

async function refreshWorkspace() {
  await refreshProjects();
  await refreshStatus();
  await loadAgents();
  await loadWorkflow();
  await loadModels();
  await loadChapters();
  await loadStorage();
}

document.querySelectorAll(".nav-item").forEach((button) => {
  button.addEventListener("click", () => {
    document.querySelectorAll(".nav-item").forEach((item) => item.classList.remove("active"));
    button.classList.add("active");
    document.querySelectorAll(".view").forEach((view) => view.classList.remove("active"));
    $(`#view-${button.dataset.view}`).classList.add("active");
    $("#page-title").textContent = button.textContent;
  });
});

$("#project-select").addEventListener("change", async (event) => {
  if (editorDirty && !confirm("目前章節有未儲存修改。切換專案會捨棄這些修改，仍要繼續嗎？")) {
    event.target.value = currentProject;
    return;
  }
  currentProject = event.target.value;
  resetChapterEditor();
  generatedText = "";
  $("#insert-generation").disabled = true;
  $("#generation-output").textContent = "尚未生成內容。";
  localStorage.setItem("writing-studio-project", currentProject);
  try {
    await refreshWorkspace();
  } catch (error) {
    toast(error.message);
  }
});

$("#create-project").addEventListener("click", async () => {
  const name = $("#project-name").value.trim();
  if (!name) return toast("請輸入專案資料夾名稱");
  try {
    const data = await api("/api/projects", {
      method: "POST",
      headers: {"Content-Type":"application/json"},
      body: JSON.stringify({name})
    });
    currentProject = data.project.id;
    resetChapterEditor();
    generatedText = "";
    $("#insert-generation").disabled = true;
    $("#generation-output").textContent = "尚未生成內容。";
    localStorage.setItem("writing-studio-project", currentProject);
    $("#project-name").value = "";
    await refreshWorkspace();
    toast(data.message);
  } catch (error) {
    toast(error.message);
  }
});

$("#quick-step").addEventListener("change", (event) => {
  localStorage.setItem(`writing-studio-step:${currentProject}`, event.target.value);
  updateQuickRoles();
});

$("#quick-role").addEventListener("change", updatePurposeHint);
$("#generation-purpose").addEventListener("change", updatePurposeHint);

$("#refresh-storage").addEventListener("click", async () => {
  try {
    await loadStorage();
    toast("專案保存清單已更新");
  } catch (error) {
    toast(error.message);
  }
});

$("#storage-search").addEventListener("input", renderStorage);

$("#upload-model").addEventListener("click", async () => {
  const file = $("#model-upload").files[0];
  if (!file) return toast("請先選擇 GGUF 檔案");
  if (!file.name.toLowerCase().endsWith(".gguf")) return toast("只接受 .gguf 模型檔案");
  const button = $("#upload-model");
  button.disabled = true;
  button.textContent = "正在上傳大型模型…";
  const form = new FormData();
  form.append("model", file);
  try {
    const data = await api("/api/models", {method:"POST", body:form});
    await loadModels();
    $("#model-path-full").value = data.model.path;
    localStorage.setItem(`writing-studio-model:${currentProject}`, data.model.path);
    $("#model-upload").value = "";
    toast(data.message);
  } catch (error) {
    toast(error.message);
  } finally {
    button.disabled = false;
    button.textContent = "上傳模型到目前專案";
  }
});

$("#model-path-full").addEventListener("change", (event) => {
  localStorage.setItem(`writing-studio-model:${currentProject}`, event.target.value);
  if (event.target.value) {
    $("#model-path").value = event.target.value;
    localStorage.setItem(`writing-studio-model-path:${currentProject}`, event.target.value);
  }
});

$("#model-path").addEventListener("change", (event) => {
  const path = event.target.value.trim();
  localStorage.setItem(`writing-studio-model-path:${currentProject}`, path);
  if (path) localStorage.setItem(`writing-studio-model:${currentProject}`, path);
});

$("#init-button").addEventListener("click", async () => {
  try {
    const data = await api("/api/init", {method:"POST"});
    toast(data.message);
    await refreshWorkspace();
  } catch (error) {
    toast(error.message);
  }
});

$("#chapter-button").addEventListener("click", async () => {
  const title = $("#chapter-title").value.trim();
  if (!title) return toast("請輸入章節標題");
  const button = $("#chapter-button");
  button.disabled = true;
  try {
    const data = await api("/api/chapter", {
      method:"POST",
      headers:{"Content-Type":"application/json"},
      body:JSON.stringify({title})
    });
    toast(data.message);
    $("#chapter-title").value = "";
    await refreshStatus();
    await loadChapters();
    const chapters = await api("/api/chapters");
    if (chapters.length) await openChapter(chapters[chapters.length - 1].filename);
  } catch (error) {
    toast(error.message);
  } finally {
    button.disabled = false;
  }
});

$("#chapter-list").addEventListener("click", async (event) => {
  const button = event.target.closest("[data-chapter]");
  if (!button) return;
  try {
    await openChapter(button.dataset.chapter);
  } catch (error) {
    toast(error.message);
  }
});

$("#chapter-editor").addEventListener("input", () => {
  editorDirty = true;
  $("#editor-status").textContent = "有尚未儲存的修改。";
});

$("#save-chapter").addEventListener("click", async () => {
  if (!currentChapter) return;
  const button = $("#save-chapter");
  button.disabled = true;
  try {
    const result = await api(`/api/chapters/${encodeURIComponent(currentChapter)}`, {
      method:"PUT",
      headers:{"Content-Type":"application/json"},
      body:JSON.stringify({content:$("#chapter-editor").value})
    });
    editorDirty = false;
    $("#editor-status").textContent = result.message;
    await loadChapters();
    await refreshStatus();
    toast(result.message);
  } catch (error) {
    toast(error.message);
  } finally {
    button.disabled = false;
  }
});

$("#insert-generation").addEventListener("click", () => {
  if (!currentChapter) return toast("請先從左側選取目標章節");
  if (!generatedText) return toast("目前沒有可加入的生成結果");
  const editor = $("#chapter-editor");
  const separator = editor.value.trim() ? "\n\n" : "";
  editor.value = `${editor.value}${separator}${generatedText}`;
  editorDirty = true;
  $("#editor-status").textContent = "已加入生成結果，請檢查後按「儲存修改」。";
  editor.focus();
});

$("#add-agent").addEventListener("click", async () => {
  const input = {
    name:$("#agent-name").value.trim(),
    role:$("#agent-role").value.trim(),
    age:$("#agent-age").value.trim(),
    tag:$("#agent-tag").value.trim()
  };
  if (!input.name || !input.role) return toast("姓名與職位為必填欄位");
  try {
    const data = await api("/api/agents", {
      method:"POST",
      headers:{"Content-Type":"application/json"},
      body:JSON.stringify(input)
    });
    ["#agent-name", "#agent-role", "#agent-age", "#agent-tag"].forEach((selector) => $(selector).value = "");
    await loadAgents();
    await loadWorkflow();
    toast(data.message);
  } catch (error) {
    toast(error.message);
  }
});

$("#agent-grid").addEventListener("click", async (event) => {
  const saveButton = event.target.closest("[data-save-agent]");
  if (saveButton) {
    const id = saveButton.dataset.saveAgent;
    const input = {
      name:$(`[data-agent-name="${CSS.escape(id)}"]`).value.trim(),
      role:$(`[data-agent-role="${CSS.escape(id)}"]`).value.trim(),
      age:$(`[data-agent-age="${CSS.escape(id)}"]`).value.trim(),
      tag:$(`[data-agent-tag="${CSS.escape(id)}"]`).value.trim()
    };
    if (!input.name || !input.role) return toast("姓名與職位不可空白");
    try {
      const data = await api(`/api/agents/${encodeURIComponent(id)}`, {
        method:"PUT",
        headers:{"Content-Type":"application/json"},
        body:JSON.stringify(input)
      });
      await loadAgents();
      await loadWorkflow();
      toast(data.message);
    } catch (error) {
      toast(error.message);
    }
    return;
  }
  const button = event.target.closest("[data-remove-agent]");
  if (!button) return;
  if (!confirm("確定移除此工作人員？流程中的指派也會一併清除。")) return;
  try {
    const data = await api(`/api/agents/${encodeURIComponent(button.dataset.removeAgent)}`, {method:"DELETE"});
    await loadAgents();
    await loadWorkflow();
    toast(data.message);
  } catch (error) {
    toast(error.message);
  }
});

$("#add-step").addEventListener("click", async () => {
  const name = $("#step-name").value.trim();
  const owners = [...$("#step-owners").querySelectorAll("input:checked")].map((input) => input.value);
  if (!name) return toast("請輸入流程階段名稱");
  try {
    const data = await api("/api/workflow", {
      method:"POST",
      headers:{"Content-Type":"application/json"},
      body:JSON.stringify({name, owners})
    });
    $("#step-name").value = "";
    renderOwnerOptions();
    await loadWorkflow();
    toast(data.message);
  } catch (error) {
    toast(error.message);
  }
});

$("#workflow-list").addEventListener("click", async (event) => {
  const saveButton = event.target.closest("[data-save-step]");
  if (saveButton) {
    const id = saveButton.dataset.saveStep;
    const name = $(`[data-step-name="${CSS.escape(id)}"]`).value.trim();
    const owners = [...document.querySelectorAll(`[data-step-owner="${CSS.escape(id)}"]:checked`)].map((input) => input.value);
    if (!name) return toast("流程階段名稱不可空白");
    try {
      const data = await api(`/api/workflow/${encodeURIComponent(id)}`, {
        method:"PUT",
        headers:{"Content-Type":"application/json"},
        body:JSON.stringify({name, owners})
      });
      await loadWorkflow();
      toast(data.message);
    } catch (error) {
      toast(error.message);
    }
    return;
  }
  const button = event.target.closest("[data-remove-step]");
  if (!button) return;
  if (!confirm("確定移除此流程階段？")) return;
  try {
    const data = await api(`/api/workflow/${encodeURIComponent(button.dataset.removeStep)}`, {method:"DELETE"});
    await loadWorkflow();
    toast(data.message);
  } catch (error) {
    toast(error.message);
  }
});

$("#generate-button").addEventListener("click", async () => {
  const model = $("#model-path").value.trim() || $("#model-path-full").value.trim();
  const prompt = $("#quick-prompt").value.trim();
  if (!model) return toast("請輸入 GGUF 模型路徑，或到模型頁選取已上傳模型");
  if (!prompt) return toast("請輸入生成提示");
  const step = workflowSteps.find((item) => item.id === $("#quick-step").value);
  if (!step) return toast("請先建立寫作流程階段");
  if (!step.owners.includes($("#quick-role").value)) {
    return toast("所選階段尚未指派執行角色，請到「寫作流程」設定");
  }
  const agent = staff.find((person) => person.name === $("#quick-role").value);
  if ($("#generation-purpose").value === "r18" && !isAdultAge(agent?.age)) {
    return toast("R18 僅限設定年齡 18 歲以上的工作人員執行");
  }
  const button = $("#generate-button");
  button.disabled = true;
  generatedText = "";
  $("#insert-generation").disabled = true;
  $("#generation-output").textContent = "正在載入模型並生成...";
  try {
    const data = await api("/api/generate", {
      method:"POST",
      headers:{"Content-Type":"application/json"},
      body:JSON.stringify({
        model, role:$("#quick-role").value, prompt,
        workflow_step_id:step.id,
        chapter_context:currentChapter ? $("#chapter-editor").value : "",
        purpose:$("#generation-purpose").value,
        gpu_layers:Number($("#gpu-layers").value || 0),
        context:Number($("#context-size").value || 4096),
        tokens:Number($("#max-tokens").value || 512)
      })
    });
    $("#generation-output").textContent = data.message;
    generatedText = data.message;
    $("#insert-generation").disabled = !currentChapter || !generatedText;
  } catch (error) {
    $("#generation-output").textContent = `生成失敗：${error.message}`;
  } finally {
    button.disabled = false;
  }
});

refreshWorkspace().catch((error) => toast(error.message));

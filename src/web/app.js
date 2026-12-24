const $ = (selector) => document.querySelector(selector);

function toast(message) {
  const element = $("#toast");
  element.textContent = message;
  element.classList.add("show");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => element.classList.remove("show"), 2600);
}

async function api(path, options) {
  const response = await fetch(path, options);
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

async function loadAgents() {
  const agents = await api("/api/agents");
  $("#agent-grid").innerHTML = agents.map((agent) => `
    <article class="agent-card">
      <div class="avatar">${agent.name[0]}</div>
      <strong>${agent.name}</strong>
      <small>${agent.age}・${agent.role}</small>
      <span class="tag">${agent.tag}</span>
    </article>
  `).join("");
}

async function loadWorkflow() {
  const steps = await api("/api/workflow");
  $("#workflow-list").innerHTML = steps.map((step) => `
    <article class="workflow-item">
      <span>${step.step}</span>
      <div><strong>${step.name}</strong><small>${step.owner}</small></div>
    </article>
  `).join("");
}

document.querySelectorAll(".nav-item").forEach((button) => {
  button.addEventListener("click", () => {
    document.querySelectorAll(".nav-item").forEach((item) => item.classList.remove("active"));
    button.classList.add("active");
    document.querySelectorAll(".view").forEach((view) => view.classList.remove("active"));
    const view = $(`#view-${button.dataset.view}`);
    view.classList.add("active");
    $("#page-title").textContent = button.textContent;
  });
});

$("#init-button").addEventListener("click", async () => {
  try {
    const data = await api("/api/init", { method: "POST" });
    toast(data.message);
    await refreshStatus();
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
      method: "POST",
      headers: {"Content-Type":"application/json"},
      body: JSON.stringify({title})
    });
    toast(data.message);
    $("#chapter-title").value = "";
    await refreshStatus();
  } catch (error) {
    toast(error.message);
  } finally {
    button.disabled = false;
  }
});

$("#generate-button").addEventListener("click", async () => {
  const model = $("#model-path").value.trim() || $("#model-path-full").value.trim();
  const prompt = $("#quick-prompt").value.trim();
  if (!model) return toast("請填入 GGUF 模型路徑");
  if (!prompt) return toast("請輸入生成提示");

  const button = $("#generate-button");
  button.disabled = true;
  $("#generation-output").textContent = "正在載入模型並生成...";
  try {
    const data = await api("/api/generate", {
      method: "POST",
      headers: {"Content-Type":"application/json"},
      body: JSON.stringify({
        model,
        role: $("#quick-role").value,
        prompt,
        gpu_layers: Number($("#gpu-layers").value || 0),
        context: Number($("#context-size").value || 4096),
        tokens: Number($("#max-tokens").value || 512)
      })
    });
    $("#generation-output").textContent = data.message;
  } catch (error) {
    $("#generation-output").textContent = `生成失敗：${error.message}`;
  } finally {
    button.disabled = false;
  }
});

refreshStatus();
loadAgents();
loadWorkflow();

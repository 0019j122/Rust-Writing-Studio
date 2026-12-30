//! AI 生成引擎：偵測 CPU／GPU／記憶體與 GGUF 模型結構，估算 VRAM 需求，
//! 提供一鍵最佳化建議（CPU＋GPU＋RAM 協同推論），並回報最近一次推論的實測速度。

use super::*;
use std::io::{BufReader, Read, Seek, SeekFrom};

#[derive(Clone, Default, Serialize)]
struct Hardware {
    cpu_name: String,
    cpu_physical_cores: u32,
    cpu_threads: u32,
    ram_total_mb: u64,
    ram_available_mb: u64,
    gpu_name: String,
    vram_total_mb: u64,
    vram_free_mb: u64,
}

static HARDWARE_CACHE: std::sync::OnceLock<Mutex<Option<(std::time::Instant, Hardware)>>> =
    std::sync::OnceLock::new();

fn hardware_info() -> Hardware {
    let cache = HARDWARE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, hardware)) = guard.as_ref() {
            if at.elapsed() < std::time::Duration::from_secs(10) {
                return hardware.clone();
            }
        }
    }
    let hardware = spawn_hardware_probe();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((std::time::Instant::now(), hardware.clone()));
    }
    hardware
}

fn spawn_hardware_probe() -> Hardware {
    let mut hardware = Hardware {
        cpu_threads: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4),
        ..Hardware::default()
    };
    hardware.cpu_physical_cores = 0;
    #[cfg(target_os = "windows")]
    {
        let script = "$ErrorActionPreference='SilentlyContinue';\
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1;\
if ($cpu) { Write-Output ('CPUNAME=' + $cpu.Name.Trim()); Write-Output ('CORES=' + $cpu.NumberOfCores) };\
$os = Get-CimInstance Win32_OperatingSystem;\
if ($os) { Write-Output ('RAMTOTAL=' + $os.TotalVisibleMemorySize); Write-Output ('RAMFREE=' + $os.FreePhysicalMemory) };\
$gpu = Get-CimInstance Win32_VideoController | Select-Object -First 1;\
if ($gpu) { Write-Output ('GPUPNP=' + $gpu.Name) }";
        if let Ok(output) = Command::new("powershell")
            .args(["-NoProfile", "-Command", script])
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout).replace('\r', "");
            for line in text.lines() {
                if let Some(value) = line.strip_prefix("CPUNAME=") {
                    hardware.cpu_name = value.trim().to_owned();
                } else if let Some(value) = line.strip_prefix("CORES=") {
                    hardware.cpu_physical_cores = value.trim().parse().unwrap_or(0);
                } else if let Some(value) = line.strip_prefix("RAMTOTAL=") {
                    hardware.ram_total_mb = value.trim().parse::<u64>().unwrap_or(0) / 1024;
                } else if let Some(value) = line.strip_prefix("RAMFREE=") {
                    hardware.ram_available_mb = value.trim().parse::<u64>().unwrap_or(0) / 1024;
                } else if let Some(value) = line.strip_prefix("GPUPNP=") {
                    hardware.gpu_name = value.trim().to_owned();
                }
            }
        }
    }
    if let Ok(output) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total,memory.free",
            "--format=csv,noheader,nounits",
        ])
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(line) = text.lines().find(|line| !line.trim().is_empty()) {
                let parts: Vec<&str> = line.split(',').map(str::trim).collect();
                if parts.len() >= 3 {
                    if !parts[0].is_empty() {
                        hardware.gpu_name = parts[0].to_owned();
                    }
                    let parse_mb = |value: &str| -> u64 {
                        value
                            .split_whitespace()
                            .next()
                            .and_then(|token| token.parse::<f64>().ok())
                            .map(|value| value.round() as u64)
                            .unwrap_or(0)
                    };
                    hardware.vram_total_mb = parse_mb(parts[1]);
                    hardware.vram_free_mb = parse_mb(parts[2]);
                }
            }
        }
    }
    if hardware.cpu_physical_cores == 0 {
        hardware.cpu_physical_cores = (hardware.cpu_threads / 2).max(1);
    }
    hardware
}

fn recommended_threads(hardware: &Hardware) -> u32 {
    let cores = hardware.cpu_physical_cores;
    let chosen = if cores >= 4 { cores } else { hardware.cpu_threads.max(cores) };
    chosen.clamp(1, 32)
}

#[derive(Default, Clone, Serialize)]
struct GgufMeta {
    architecture: String,
    layers: u32,
    embedding_length: u32,
    head_count: u32,
    head_count_kv: u32,
    context_length: u32,
}

fn take_bytes<R: Read>(reader: &mut R, count: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; count];
    reader.read_exact(&mut buf)?;
    Ok(buf)
}

fn read_u32<R: Read>(reader: &mut R) -> std::io::Result<u32> {
    let buf = take_bytes(reader, 4)?;
    Ok(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
}

fn read_u64<R: Read>(reader: &mut R) -> std::io::Result<u64> {
    let buf = take_bytes(reader, 8)?;
    Ok(u64::from_le_bytes([
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
    ]))
}

fn read_gguf_string<R: Read>(reader: &mut R) -> std::io::Result<String> {
    let len = read_u64(reader)?;
    if len > 16 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "GGUF string too large",
        ));
    }
    let bytes = take_bytes(reader, len as usize)?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

fn skip_bytes<R: Read + Seek>(reader: &mut R, count: u64) -> std::io::Result<()> {
    let position = reader.stream_position()?;
    reader.seek(SeekFrom::Start(position.saturating_add(count)))?;
    Ok(())
}

fn scalar_size(value_type: u32) -> Option<u64> {
    match value_type {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4 | 5 | 6 => Some(4),
        10 | 11 | 12 => Some(8),
        _ => None,
    }
}

fn skip_gguf_value<R: Read + Seek>(reader: &mut R, value_type: u32) -> std::io::Result<()> {
    if let Some(size) = scalar_size(value_type) {
        return skip_bytes(reader, size);
    }
    match value_type {
        8 => {
            let len = read_u64(reader)?;
            skip_bytes(reader, len)
        }
        9 => {
            let elem_type = read_u32(reader)?;
            let len = read_u64(reader)?;
            if elem_type == 8 {
                for _ in 0..len {
                    let len = read_u64(reader)?;
                    skip_bytes(reader, len)?;
                }
                Ok(())
            } else if let Some(size) = scalar_size(elem_type) {
                let total = size.checked_mul(len).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "GGUF array too large")
                })?;
                skip_bytes(reader, total)
            } else {
                for _ in 0..len.min(1_000_000) {
                    skip_gguf_value(reader, elem_type)?;
                }
                Ok(())
            }
        }
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unknown GGUF value type",
        )),
    }
}

/// 讀 GGUF 標頭與常用 metadata；只讀到需要的鍵就停，避免掃完整個詞表。
fn read_gguf_meta(path: &FsPath) -> GgufMeta {
    let mut meta = GgufMeta::default();
    let Ok(file) = std::fs::File::open(path) else {
        return meta;
    };
    let mut reader = BufReader::new(file);
    let Ok(magic) = take_bytes(&mut reader, 4) else {
        return meta;
    };
    if magic != b"GGUF" {
        return meta;
    }
    let Ok(version) = read_u32(&mut reader) else {
        return meta;
    };
    if !(1..=3).contains(&version) {
        return meta;
    }
    let _tensor_count = read_u64(&mut reader).unwrap_or(0);
    let kv_count = read_u64(&mut reader).unwrap_or(0);

    let mut arch = String::new();
    let mut values: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for scanned in 0..kv_count.min(4096) {
        let Ok(key) = read_gguf_string(&mut reader) else {
            break;
        };
        let Ok(value_type) = read_u32(&mut reader) else {
            break;
        };
        if value_type == 8 {
            let Ok(value) = read_gguf_string(&mut reader) else {
                break;
            };
            if key == "general.architecture" {
                arch = value;
            }
            continue;
        }
        if value_type == 9 {
            let Ok(elem_type) = read_u32(&mut reader) else {
                break;
            };
            let Ok(len) = read_u64(&mut reader) else {
                break;
            };
            if key.ends_with("attention.head_count_kv") && elem_type == 4 && len > 0 {
                let Ok(first) = read_u32(&mut reader) else {
                    break;
                };
                values.insert(key, first as u64);
                if len > 1 && skip_bytes(&mut reader, (len - 1) * 4).is_err() {
                    break;
                }
            } else if elem_type == 8 {
                let mut ok = true;
                for _ in 0..len {
                    let Ok(str_len) = read_u64(&mut reader) else {
                        ok = false;
                        break;
                    };
                    if skip_bytes(&mut reader, str_len).is_err() {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    break;
                }
            } else if let Some(size) = scalar_size(elem_type) {
                if skip_bytes(&mut reader, size.saturating_mul(len)).is_err() {
                    break;
                }
            } else {
                let mut ok = true;
                for _ in 0..len.min(1_000_000) {
                    if skip_gguf_value(&mut reader, elem_type).is_err() {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    break;
                }
            }
        } else {
            match value_type {
                4 | 10 => {
                    let Ok(value) = (if value_type == 4 {
                        read_u32(&mut reader).map(|v| v as u64)
                    } else {
                        read_u64(&mut reader)
                    }) else {
                        break;
                    };
                    values.insert(key, value);
                }
                _ => {
                    if skip_gguf_value(&mut reader, value_type).is_err() {
                        break;
                    }
                }
            }
        }
        if !arch.is_empty() {
            let mut count = 0u32;
            for suffix in [
                "block_count",
                "embedding_length",
                "attention.head_count",
                "attention.head_count_kv",
                "context_length",
            ] {
                if values.contains_key(&format!("{arch}.{suffix}")) {
                    count += 1;
                }
            }
            if count >= 5 || (scanned >= 256 && count >= 4) {
                break;
            }
        }
    }
    let get = |suffix: &str| -> u32 {
        values
            .get(&format!("{arch}.{suffix}"))
            .copied()
            .unwrap_or(0) as u32
    };
    meta.architecture = arch.clone();
    meta.layers = get("block_count");
    meta.embedding_length = get("embedding_length");
    meta.head_count = get("attention.head_count");
    meta.head_count_kv = get("attention.head_count_kv");
    meta.context_length = get("context_length");
    meta
}

fn kv_bytes_per_token(layers: f64, kv_heads: f64, head_dim: f64, bytes_per_element: f64) -> f64 {
    2.0 * layers * kv_heads * head_dim * bytes_per_element
}

fn kv_type_bytes(cache_type: &str) -> f64 {
    match cache_type {
        "q8_0" => 34.0 / 32.0,
        "q4_0" => 18.0 / 32.0,
        _ => 2.0,
    }
}

fn llama_binary_path(settings: &Settings) -> String {
    clean_win_path(
        &settings
            .llama_cli_path
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "llama-cli".to_owned()),
    )
}

fn llama_version(llama_cli: &str) -> String {
    match Command::new(llama_cli).arg("--version").output() {
        Ok(output) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            text.lines()
                .find(|line| line.to_lowercase().contains("version"))
                .map(|line| line.trim().to_owned())
                .unwrap_or_else(|| "已安裝".to_owned())
        }
        Err(_) => String::new(),
    }
}

fn build_report(state: &AppState, settings: &Settings) -> Value {
    let hardware = hardware_info();
    let llama_cli = llama_binary_path(settings);
    let version = llama_version(&llama_cli);
    let llama_found = !version.is_empty();

    let model_path = settings.model_path.clone().map(|path| clean_win_path(&path));
    let (model_exists, model_bytes, meta) = match model_path.as_deref() {
        Some(path) => {
            let fs_path = FsPath::new(path);
            let size = std::fs::metadata(fs_path).map(|m| m.len()).unwrap_or(0);
            let exists = size >= 10_000_000;
            let meta = if exists {
                read_gguf_meta(fs_path)
            } else {
                GgufMeta::default()
            };
            (exists, size, meta)
        }
        None => (false, 0, GgufMeta::default()),
    };
    let model_mb = model_bytes as f64 / 1_048_576.0;
    let model_name = model_path
        .as_deref()
        .and_then(|path| FsPath::new(path).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_owned();

    let layers = if meta.layers > 0 { meta.layers } else { 32 } as f64;
    let head_dim = if meta.head_count > 0 && meta.embedding_length > 0 {
        (meta.embedding_length / meta.head_count).max(1)
    } else {
        128
    } as f64;
    let kv_heads = if meta.head_count_kv > 0 {
        meta.head_count_kv
    } else if meta.head_count > 0 {
        meta.head_count
    } else {
        8
    } as f64;

    let threads = recommended_threads(&hardware);
    let has_model = model_exists && model_mb > 0.0;
    let has_vram = hardware.vram_total_mb > 0;

    let kv_mb = |ctx: u32, cache_type: &str| -> f64 {
        kv_bytes_per_token(layers, kv_heads, head_dim, kv_type_bytes(cache_type))
            * ctx as f64
            / 1_048_576.0
    };
    let buffer_mb = 512.0;

    let mode: String;
    let gpu_layers: i32;
    let ctx_size: u32;
    let flash_attn = "auto".to_owned();
    let mut cache_k = "f16".to_owned();
    let mut cache_v = "f16".to_owned();
    let mut batch_size: u32 = 1024;
    let mut ubatch_size: u32 = 512;
    let mut est_total_mb = 0.0;
    let mut tips: Vec<String> = Vec::new();

    if !has_model {
        mode = "尚未就緒".to_owned();
        tips.push("尚未設定可用的 GGUF 模型，請先選擇模型。".to_owned());
        gpu_layers = settings.gpu_layers.unwrap_or(999);
        ctx_size = settings.ctx_size.unwrap_or(8192);
    } else if !has_vram {
        mode = "CPU ＋ 系統記憶體".to_owned();
        gpu_layers = settings.gpu_layers.unwrap_or(999);
        ctx_size = settings.ctx_size.unwrap_or(8192);
        cache_k = "q8_0".to_owned();
        cache_v = "q8_0".to_owned();
        est_total_mb = model_mb + kv_mb(ctx_size, "q8_0") + buffer_mb;
        tips.push("沒有偵測到 NVIDIA GPU 的可用 VRAM（nvidia-smi 無回應），引擎將依 llama.cpp 後端自動分配。".to_owned());
    } else {
        let free = hardware.vram_free_mb as f64;
        let candidates: [(u32, &str, &str); 5] = [
            (8192, "f16", "f16"),
            (8192, "q8_0", "q8_0"),
            (4096, "f16", "f16"),
            (4096, "q8_0", "q8_0"),
            (2048, "q8_0", "q8_0"),
        ];
        let mut picked: Option<(u32, &str, &str, f64)> = None;
        for (ctx, k, v) in candidates {
            let needed = model_mb + kv_mb(ctx, k) + buffer_mb;
            if needed <= free {
                picked = Some((ctx, k, v, needed));
                break;
            }
        }
        if let Some((ctx, k, v, needed)) = picked {
            gpu_layers = 999;
            ctx_size = ctx;
            cache_k = k.to_owned();
            cache_v = v.to_owned();
            est_total_mb = needed;
            mode = "全 GPU 加速".to_owned();
            if k == "q8_0" {
                tips.push(format!(
                    "KV cache 用量化 q8_0 可省下約 {:.0} MB VRAM，讓 ctx {} 完整放進 GPU。",
                    kv_mb(ctx, "f16") - kv_mb(ctx, "q8_0"),
                    ctx
                ));
            }
            if ctx < 8192 && meta.context_length >= 8192 {
                tips.push(format!(
                    "GPU 餘量不足以完整載入 ctx 8192（需約 {:.0} MB），建議先用 ctx {}。",
                    model_mb + kv_mb(8192, "q8_0") + buffer_mb,
                    ctx
                ));
            }
            batch_size = 1024;
            ubatch_size = 512;
        } else {
            // 權重放不進 VRAM：部分層留在 GPU，其餘交給 CPU＋系統記憶體。
            let ctx = 4096u32.min(meta.context_length.max(2048));
            let k = "q8_0";
            let kv_partial = kv_mb(ctx, k) * 0.7;
            let weight_budget = (free - buffer_mb - kv_partial).max(0.0);
            let fraction = (weight_budget / model_mb).clamp(0.0, 1.0);
            let offload_layers = (layers * fraction).floor() as i32;
            gpu_layers = if offload_layers <= 0 { 0 } else { offload_layers.min(layers as i32) };
            ctx_size = ctx;
            cache_k = k.to_owned();
            cache_v = k.to_owned();
            batch_size = 512;
            ubatch_size = 256;
            est_total_mb = model_mb + kv_mb(ctx, k) + buffer_mb;
            mode = if gpu_layers == 0 {
                "CPU 模式".to_owned()
            } else {
                format!(
                    "CPU＋GPU 混合（{}/{} 層在 GPU）",
                    gpu_layers, layers as i32
                )
            };
            tips.push(format!(
                "模型 {:.0} MB 超過可用 VRAM {:.0} MB：建議卸載 {} 層到 GPU，其餘由 CPU 與系統記憶體分擔。",
                model_mb, free, gpu_layers.max(0)
            ));
            if hardware.ram_available_mb > 0
                && (hardware.ram_available_mb as f64) < model_mb * (1.0 - fraction).max(0.25)
            {
                tips.push("可用系統記憶體偏低，混合模式可能不足；請關閉其他程式或改用較小模型。".to_owned());
            }
        }
    }

    if has_model && !llama_found {
        tips.push("找不到 llama-cli，請確認已安裝 llama.cpp 並加入 PATH，或在下方填入完整路徑。".to_owned());
    }
    if has_model && has_vram && llama_found {
        let current_layers = settings.gpu_layers.unwrap_or(999);
        let current_ctx = settings.ctx_size.unwrap_or(8192);
        if current_layers != gpu_layers
            || current_ctx != ctx_size
            || settings.cache_type_k.as_deref().unwrap_or("f16") != cache_k
        {
            tips.push("目前推論設定與引擎建議不同，可按「一鍵套用最佳化」同步。".to_owned());
        }
    }

    let api_enabled = provider::is_enabled(settings);
    let api_ready_error = if api_enabled {
        provider::readiness(settings).err().unwrap_or_default()
    } else {
        String::new()
    };
    if api_enabled {
        tips.insert(
            0,
            "外部 API 已啟用：生成、檢討與修訂會使用外部端點；以下本機模型與硬體估算僅供切回本機引擎時參考。"
                .to_owned(),
        );
    }
    let api_base_url = settings.api_base_url.clone().unwrap_or_default();
    let api_host = provider::host_label(&api_base_url);
    let api_key_set = settings
        .api_key
        .as_deref()
        .map(provider::clean_api_key)
        .is_some_and(|key| !key.is_empty());

    let quant = model_name
        .rsplit('.')
        .nth(1)
        .filter(|part| part.len() <= 8)
        .unwrap_or("")
        .to_owned();

    let stats = state
        .engine_stats
        .lock()
        .ok()
        .and_then(|slot| slot.clone());

    json!({
        "ok": true,
        "hardware": hardware,
        "model": {
            "path": model_path,
            "name": model_name,
            "exists": model_exists,
            "size_mb": model_mb.round() as u64,
            "architecture": meta.architecture,
            "layers": meta.layers,
            "embedding_length": meta.embedding_length,
            "head_count": meta.head_count,
            "head_count_kv": meta.head_count_kv,
            "context_length": meta.context_length,
            "quant": quant,
        },
        "llama": {
            "path": llama_cli,
            "found": llama_found,
            "version": version,
        },
        "estimate": {
            "mode": mode,
            "kv_f16_8k_mb": kv_mb(8192, "f16").round() as u64,
            "kv_q8_8k_mb": kv_mb(8192, "q8_0").round() as u64,
            "buffer_mb": buffer_mb,
            "total_at_recommended_mb": est_total_mb.round() as u64,
            "fits_full_gpu": gpu_layers >= 999,
            "recommended": {
                "gpu_layers": gpu_layers,
                "ctx_size": ctx_size,
                "threads": threads,
                "threads_batch": threads,
                "batch_size": batch_size,
                "ubatch_size": ubatch_size,
                "flash_attn": flash_attn,
                "cache_type_k": cache_k,
                "cache_type_v": cache_v,
            }
        },
        "stats": stats,
        "api": {
            "enabled": api_enabled,
            "ready": api_enabled && api_ready_error.is_empty(),
            "base_url": api_base_url,
            "host": api_host,
            "model": settings.api_model.clone().unwrap_or_default(),
            "key_set": api_key_set,
            "error": api_ready_error,
        },
        "tips": tips
    })
}

pub(crate) async fn engine_report(
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let report = tokio::task::spawn_blocking(move || build_report(&state, &settings))
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(report))
}

pub(crate) async fn benchmark_engine(
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let prompt = "請用繁體中文寫一句 20 字以內的短句，主題是清晨的雪。只輸出那一句，不要解釋。";
    let draft = run_llama(&state, &settings, prompt, 24, 0.3, 2048).await?;
    let mut stats = state.engine_stats.lock().map_err(ApiError::internal)?;
    if let Some(stats) = stats.as_mut() {
        stats.label = "引擎測試".to_owned();
    }
    let stats_value = stats.clone();
    Ok(Json(json!({"ok": true, "draft": draft, "stats": stats_value})))
}

/// 從 llama-cli 輸出解析 prompt／生成 token 數與每秒 token 數。
/// 新版 build 在 stdout 印 `[ Prompt: 16.7 t/s | Generation: 15.6 t/s ]`；
/// 舊版 build 在 stderr 印 `prompt eval time = ... tokens per second`。
pub(crate) fn parse_llama_stats(text: &str) -> (u32, f64, u32, f64) {
    if let Some(line) = text
        .lines()
        .rev()
        .find(|line| line.contains("Prompt:") && line.contains("Generation:"))
    {
        let prompt_tps = line
            .split("Prompt:")
            .nth(1)
            .and_then(|rest| rest.trim_start().split_whitespace().next())
            .and_then(|token| token.parse::<f64>().ok())
            .unwrap_or(0.0);
        let eval_tps = line
            .split("Generation:")
            .nth(1)
            .and_then(|rest| rest.trim_start().split_whitespace().next())
            .and_then(|token| token.parse::<f64>().ok())
            .unwrap_or(0.0);
        if prompt_tps > 0.0 || eval_tps > 0.0 {
            return (0, prompt_tps, 0, eval_tps);
        }
    }
    let mut prompt_tokens = 0u32;
    let mut prompt_tps = 0.0f64;
    let mut eval_tokens = 0u32;
    let mut eval_tps = 0.0f64;
    for line in text.lines() {
        let is_prompt = line.contains("prompt eval time");
        let is_eval = !is_prompt && line.contains("eval time") && line.contains("tokens per second");
        if !is_prompt && !is_eval {
            continue;
        }
        let Some((tokens, tps)) = parse_stat_line(line) else {
            continue;
        };
        if is_prompt {
            prompt_tokens = tokens;
            prompt_tps = tps;
        } else {
            eval_tokens = tokens;
            eval_tps = tps;
        }
    }
    (prompt_tokens, prompt_tps, eval_tokens, eval_tps)
}

fn parse_stat_line(line: &str) -> Option<(u32, f64)> {
    let slash = line.find("ms /")? + 4;
    let tokens = line[slash..]
        .trim_start()
        .split_whitespace()
        .next()?
        .parse::<u32>()
        .ok()?;
    let idx = line.find("tokens per second")?;
    let before = line[..idx].trim_end();
    let tps_text = before
        .rsplit(|ch: char| ch.is_whitespace() || ch == ',' || ch == '(')
        .next()?;
    let tps = tps_text.parse::<f64>().ok()?;
    Some((tokens, tps))
}

pub(crate) fn engine_mode_label(gpu_layers: i32) -> String {
    if gpu_layers >= 900 {
        "全 GPU 加速".to_owned()
    } else if gpu_layers <= 0 {
        "CPU 模式".to_owned()
    } else {
        format!("CPU＋GPU 混合（{gpu_layers} 層 GPU）")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_llama_perf_stats() {
        let stderr = "llama_perf_context_print: prompt eval time = 1234.56 ms / 123 tokens ( 10.04 ms per token,    99.61 tokens per second)\n\
llama_perf_context_print:        eval time = 4567.89 ms / 45 tokens ( 101.51 ms per token,     9.85 tokens per second)\n\
llama_perf_context_print:       total time = 5802.45 ms / 168 tokens\n";
        let (pt, ptps, et, etps) = parse_llama_stats(stderr);
        assert_eq!(pt, 123);
        assert!((ptps - 99.61).abs() < 0.01);
        assert_eq!(et, 45);
        assert!((etps - 9.85).abs() < 0.01);
    }

    #[test]
    fn parses_stats_when_eval_line_has_no_tokens_per_second_suffix() {
        let stderr = "eval time = 100.00 ms / 2 runs ( 50.00 ms per token, 20.00 tokens per second)\n";
        let (_, _, et, etps) = parse_llama_stats(stderr);
        assert_eq!(et, 2);
        assert!((etps - 20.0).abs() < 0.01);
    }

    #[test]
    fn parses_new_style_timing_line() {
        let stdout = "Hello!\n\n[ Prompt: 16.7 t/s | Generation: 15.6 t/s ]\n\nExiting...\n";
        let (_, ptps, _, etps) = parse_llama_stats(stdout);
        assert!((ptps - 16.7).abs() < 0.01);
        assert!((etps - 15.6).abs() < 0.01);
    }

    #[test]
    fn kv_cache_quantization_sizes() {
        assert!(kv_type_bytes("f16") > kv_type_bytes("q8_0"));
        assert!(kv_type_bytes("q8_0") > kv_type_bytes("q4_0"));
    }
}

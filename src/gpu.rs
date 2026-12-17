//! Mesures GPU.
//! - Utilisation : compteurs PDH « GPU Engine », même calcul que le Gestionnaire des tâches
//!   (somme par moteur sur tous les processus, puis moteur le plus chargé).
//! - Température : NVML (nvml.dll du pilote NVIDIA), chargé dynamiquement.

use std::{
    collections::HashMap,
    ffi::c_void,
    mem::transmute_copy,
    ptr::null_mut,
    time::{Duration, Instant},
};

use windows::{
    core::{w, HSTRING, PCSTR},
    Win32::{
        Foundation::HMODULE,
        Graphics::Dxgi::{
            CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
        },
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Performance::{
                PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
                PdhGetFormattedCounterArrayW, PdhOpenQueryW, PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W,
                PDH_FMT_DOUBLE,
            },
        },
    },
};

const RETRY: Duration = Duration::from_secs(5);
/// Échecs de lecture PDH consécutifs tolérés avant de rouvrir la requête.
const MAX_FAILURES: u32 = 5;
/// Intervalle minimal entre deux entrées de journal hors mode trace.
const NOTE_INTERVAL: Duration = Duration::from_secs(60);
const PDH_MORE_DATA: u32 = 0x8000_07D2;
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
const PDH_CSTATUS_NEW_DATA: u32 = 1;
const NVIDIA_VENDOR_ID: u32 = 0x10DE;

#[derive(Clone, Copy, Default)]
pub struct Sample {
    pub util: Option<f32>,
    pub temp: Option<u32>,
}

pub struct Gpu {
    /// Nom affiché, sans « NVIDIA » ni « GeForce » (ex. « RTX 4090 »).
    pub name: String,
    description: String,
    luid_tag: Vec<u8>,
    pdh: Option<Pdh>,
    pdh_retry: Instant,
    items: Vec<u64>,
    engines: HashMap<Vec<u16>, f32>,
    failures: u32,
    /// Variable d'environnement GPU_WIDGET_TRACE : chaque relevé va au journal.
    trace: bool,
    last_note: Option<Instant>,
    nvml: Option<NvmlLib>,
    nvml_device: Option<*mut c_void>,
    nvml_retry: Instant,
}

impl Gpu {
    /// Choisit la carte dont le nom contient `filter`, sinon la première NVIDIA,
    /// sinon la première carte matérielle.
    pub fn new(filter: &str) -> Self {
        let adapter = choose_adapter(&enumerate_adapters(), filter);
        let (description, vendor, luid_tag) = match adapter {
            Some(d) => (
                utf16_string(&d.Description),
                d.VendorId,
                format!(
                    "luid_0x{:08X}_0x{:08X}",
                    d.AdapterLuid.HighPart as u32, d.AdapterLuid.LowPart
                )
                .into_bytes(),
            ),
            None => (String::new(), 0, Vec::new()),
        };
        let name = description
            .trim_start_matches("NVIDIA ")
            .trim_start_matches("GeForce ")
            .to_string();
        let nvml = if vendor == NVIDIA_VENDOR_ID {
            NvmlLib::load()
        } else {
            None
        };
        Self {
            name,
            description,
            pdh: if luid_tag.is_empty() { None } else { Pdh::open() },
            luid_tag,
            pdh_retry: Instant::now() + RETRY,
            items: Vec::new(),
            engines: HashMap::new(),
            failures: 0,
            trace: std::env::var_os("GPU_WIDGET_TRACE").is_some(),
            last_note: None,
            nvml,
            nvml_device: None,
            nvml_retry: Instant::now(),
        }
    }

    pub fn sample(&mut self) -> Sample {
        Sample {
            util: self.sample_utilization(),
            temp: self.sample_temperature(),
        }
    }

    fn sample_utilization(&mut self) -> Option<f32> {
        if self.luid_tag.is_empty() {
            return None;
        }
        if self.pdh.is_none() {
            if Instant::now() < self.pdh_retry {
                return None;
            }
            self.pdh = Pdh::open();
            self.pdh_retry = Instant::now() + RETRY;
            // Le premier relevé sert de référence : valeur disponible au tour suivant.
            return None;
        }
        match self.read_pdh() {
            Ok((value, stats)) => {
                self.failures = 0;
                if self.trace {
                    let invalid = match stats.invalid {
                        0 => String::new(),
                        n => format!(", {n} invalides ignorées (statut 0x{:08X})", stats.status),
                    };
                    crate::log_line(&format!("trace : {value:.1} % sur {} instances{invalid}", stats.instances));
                }
                Some(value)
            }
            Err(status) => {
                self.failures += 1;
                let failures = self.failures;
                self.note(&format!("PDH : lecture en échec (statut 0x{status:08X}, {failures} de suite)"));
                // Un échec isolé est toléré ; la requête n'est rouverte qu'après plusieurs.
                if failures >= MAX_FAILURES {
                    self.pdh = None;
                    self.pdh_retry = Instant::now() + RETRY;
                    self.failures = 0;
                }
                None
            }
        }
    }

    /// Journal limité à une entrée par minute (sans limite en mode trace).
    fn note(&mut self, message: &str) {
        let due = self.last_note.is_none_or(|t| t.elapsed() >= NOTE_INTERVAL);
        if self.trace || due {
            crate::log_line(message);
            self.last_note = Some(Instant::now());
        }
    }

    /// Utilisation du moteur le plus chargé, ou le statut PDH de l'échec.
    fn read_pdh(&mut self) -> std::result::Result<(f32, ReadStats), u32> {
        let Some(pdh) = self.pdh.as_ref() else {
            return Err(0);
        };
        let (query, counter) = (pdh.query, pdh.counter);
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100);
        let mut count = 0u32;
        // SAFETY: requête PDH ouverte ; le tampon (Vec<u64>, aligné sur 8) et sa taille
        // en octets sont transmis ensemble.
        unsafe {
            let collected = PdhCollectQueryData(query);
            if collected != 0 {
                return Err(collected);
            }
            for _ in 0..3 {
                let mut size = (self.items.len() * 8) as u32;
                let buffer = (!self.items.is_empty())
                    .then(|| self.items.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>());
                let status =
                    PdhGetFormattedCounterArrayW(counter, format, &mut size, &mut count, buffer);
                if status == 0 {
                    let items = std::slice::from_raw_parts(
                        self.items.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                        count as usize,
                    );
                    return Ok(busiest_engine(items, &self.luid_tag, &mut self.engines));
                }
                if status != PDH_MORE_DATA {
                    return Err(status);
                }
                // Marge : de nouveaux processus peuvent apparaître entre deux appels.
                self.items.resize((size as usize).div_ceil(8) + 64, 0);
            }
        }
        Err(PDH_MORE_DATA)
    }

    fn sample_temperature(&mut self) -> Option<u32> {
        let lib = self.nvml.as_ref()?;
        if self.nvml_device.is_none() {
            if Instant::now() < self.nvml_retry {
                return None;
            }
            self.nvml_device = lib.open_device(&self.description);
            if self.nvml_device.is_none() {
                self.nvml_retry = Instant::now() + RETRY;
                return None;
            }
        }
        let device = self.nvml_device?;
        let mut value = 0u32;
        // SAFETY: handle NVML valide tant que NVML est initialisé ; sortie locale.
        if unsafe { (lib.temperature)(device, 0, &mut value) } == 0 {
            return Some(value);
        }
        // Pilote redémarré ou NVML en erreur : on réessaiera plus tard.
        // SAFETY: NVML a été initialisé par open_device.
        unsafe { (lib.shutdown)() };
        self.nvml_device = None;
        self.nvml_retry = Instant::now() + RETRY;
        None
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        if let (Some(lib), Some(_)) = (&self.nvml, self.nvml_device) {
            // SAFETY: NVML initialisé (un device est ouvert).
            unsafe { (lib.shutdown)() };
        }
    }
}

/// Requête PDH sur tous les moteurs GPU (le caractère générique suit les nouveaux processus).
struct Pdh {
    query: isize,
    counter: isize,
}

impl Pdh {
    fn open() -> Option<Self> {
        // SAFETY: sorties locales ; la requête est fermée en cas d'échec.
        unsafe {
            let mut query = 0;
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            let mut counter = 0;
            let path = w!("\\GPU Engine(*)\\Utilization Percentage");
            if PdhAddEnglishCounterW(query, path, 0, &mut counter) != 0 {
                let _ = PdhCloseQuery(query);
                return None;
            }
            let _ = PdhCollectQueryData(query);
            Some(Self { query, counter })
        }
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        // SAFETY: requête ouverte par Pdh::open.
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

/// Bilan d'une lecture PDH, pour le mode trace.
#[derive(Default)]
struct ReadStats {
    /// Instances (processus x moteur) de la carte suivie.
    instances: u32,
    /// Instances de la carte ignorées faute de valeur valide.
    invalid: u32,
    /// Dernier statut invalide rencontré.
    status: u32,
}

/// Somme par moteur (« phys_N_eng_M ») des instances de la carte, puis maximum.
fn busiest_engine(
    items: &[PDH_FMT_COUNTERVALUE_ITEM_W],
    luid_tag: &[u8],
    engines: &mut HashMap<Vec<u16>, f32>,
) -> (f32, ReadStats) {
    engines.clear();
    let mut stats = ReadStats::default();
    for item in items {
        if item.szName.is_null() {
            continue;
        }
        // SAFETY: chaîne terminée par NUL fournie par PDH, valide le temps de l'appel.
        let name = unsafe { item.szName.as_wide() };
        let Some(luid_at) = find_ascii(name, luid_tag, 0) else {
            continue;
        };
        stats.instances += 1;
        if item.FmtValue.CStatus > PDH_CSTATUS_NEW_DATA {
            stats.invalid += 1;
            stats.status = item.FmtValue.CStatus;
            continue;
        }
        let Some(start) = find_ascii(name, b"phys_", luid_at) else {
            continue;
        };
        let Some(end) = find_ascii(name, b"_engtype_", start) else {
            continue;
        };
        // SAFETY: valeur demandée au format double.
        let value = unsafe { item.FmtValue.Anonymous.doubleValue } as f32;
        *engines.entry(name[start..end].to_vec()).or_insert(0.0) += value;
    }
    let busiest = engines.values().copied().fold(0.0, f32::max).clamp(0.0, 100.0);
    (busiest, stats)
}

/// Recherche ASCII insensible à la casse dans une chaîne UTF-16.
fn find_ascii(haystack: &[u16], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&i| {
        haystack[i..i + needle.len()]
            .iter()
            .zip(needle)
            .all(|(&c, &n)| c < 128 && (c as u8).eq_ignore_ascii_case(&n))
    })
}

fn enumerate_adapters() -> Vec<DXGI_ADAPTER_DESC1> {
    let mut adapters = Vec::new();
    // SAFETY: énumération DXGI en lecture seule.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return adapters;
        };
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            if let Ok(desc) = adapter.GetDesc1() {
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 {
                    adapters.push(desc);
                }
            }
            index += 1;
        }
    }
    adapters
}

fn choose_adapter(adapters: &[DXGI_ADAPTER_DESC1], filter: &str) -> Option<DXGI_ADAPTER_DESC1> {
    let wanted = filter.to_lowercase();
    let by_name = (!wanted.is_empty())
        .then(|| {
            adapters
                .iter()
                .find(|d| utf16_string(&d.Description).to_lowercase().contains(&wanted))
        })
        .flatten();
    by_name
        .or_else(|| adapters.iter().find(|d| d.VendorId == NVIDIA_VENDOR_ID))
        .or_else(|| adapters.first())
        .copied()
}

fn utf16_string(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

type NvmlVoid = unsafe extern "C" fn() -> u32;
type NvmlCount = unsafe extern "C" fn(*mut u32) -> u32;
type NvmlHandle = unsafe extern "C" fn(u32, *mut *mut c_void) -> u32;
type NvmlName = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> u32;
type NvmlTemperature = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> u32;

/// Fonctions NVML résolues une fois ; la DLL reste chargée jusqu'à la fin du processus.
struct NvmlLib {
    init: NvmlVoid,
    shutdown: NvmlVoid,
    count: NvmlCount,
    handle: NvmlHandle,
    name: NvmlName,
    temperature: NvmlTemperature,
}

impl NvmlLib {
    fn load() -> Option<Self> {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let system = HSTRING::from(format!("{root}\\System32\\nvml.dll"));
        // SAFETY: chargement de la DLL du pilote et résolution de symboles NVML documentés,
        // convertis vers leurs signatures C exactes.
        unsafe {
            let module = LoadLibraryW(&system)
                .or_else(|_| LoadLibraryW(w!("C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvml.dll")))
                .ok()?;
            Some(Self {
                init: symbol(module, b"nvmlInit_v2\0")?,
                shutdown: symbol(module, b"nvmlShutdown\0")?,
                count: symbol(module, b"nvmlDeviceGetCount_v2\0")?,
                handle: symbol(module, b"nvmlDeviceGetHandleByIndex_v2\0")?,
                name: symbol(module, b"nvmlDeviceGetName\0")?,
                temperature: symbol(module, b"nvmlDeviceGetTemperature\0")?,
            })
        }
    }

    /// Initialise NVML et retrouve le GPU par son nom (sinon le premier).
    fn open_device(&self, description: &str) -> Option<*mut c_void> {
        // SAFETY: appels NVML avec sorties locales ; shutdown si aucun GPU n'est trouvé.
        unsafe {
            if (self.init)() != 0 {
                return None;
            }
            let mut total = 0u32;
            let mut first = None;
            if (self.count)(&mut total) == 0 {
                for index in 0..total {
                    let mut device = null_mut();
                    if (self.handle)(index, &mut device) != 0 {
                        continue;
                    }
                    first.get_or_insert(device);
                    let mut buffer = [0u8; 96];
                    if (self.name)(device, buffer.as_mut_ptr(), buffer.len() as u32) == 0 {
                        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
                        if String::from_utf8_lossy(&buffer[..end]).eq_ignore_ascii_case(description) {
                            return Some(device);
                        }
                    }
                }
            }
            if first.is_none() {
                (self.shutdown)();
            }
            first
        }
    }
}

/// Résout un symbole et le convertit vers le type de fonction attendu.
unsafe fn symbol<T: Copy>(module: HMODULE, name: &'static [u8]) -> Option<T> {
    let address = GetProcAddress(module, PCSTR(name.as_ptr()))?;
    Some(transmute_copy(&address))
}

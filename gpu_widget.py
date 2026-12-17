"""Widget GPU : utilisation et température d'un GPU NVIDIA, façon Gestionnaire des tâches.

Lecture directe via NVML (nvml.dll installée avec le pilote NVIDIA), sans dépendance pip.
Lancer avec pythonw.exe pour ne pas ouvrir de console.
"""

import ctypes
import json
import os
import time
import tkinter as tk
import tkinter.font as tkfont
import traceback
from collections import deque
from ctypes import wintypes

# Apparence (inspirée de la tuile GPU du Gestionnaire des tâches)
BG = "#1f1f1f"
BORDER = "#3a3a3a"
SPARK_BORDER = "#a64dd9"
SPARK_FILL = "#4b2560"
SPARK_LINE = "#c77dff"
TEXT_MAIN = "#ffffff"
TEXT_DIM = "#c8c8c8"
ALPHA = 0.95

SAMPLE_MS = 1000  # période d'échantillonnage
RETRY_S = 5.0  # délai entre deux tentatives d'initialisation NVML
HISTORY = 60  # points du mini-graphe (60 s)
SPARK_W, SPARK_H = 60, 40

BASE_DIR = os.path.dirname(os.path.abspath(__file__))
CONFIG_PATH = os.path.join(BASE_DIR, "gpu_widget.json")
LOG_PATH = os.path.join(BASE_DIR, "gpu_widget.log")
MUTEX_NAME = "Local\\VocabaseGpuWidget"
ERROR_ALREADY_EXISTS = 183
NVML_SUCCESS = 0
NVML_TEMPERATURE_GPU = 0
NBSP = "\u00a0"
DEFAULT_CONFIG = {"x": None, "y": None, "gpu_index": 0, "topmost": True}


class NvmlUtilization(ctypes.Structure):
    _fields_ = [("gpu", ctypes.c_uint), ("memory", ctypes.c_uint)]


class NvmlGpu:
    """Accès minimal à NVML via ctypes."""

    def __init__(self, index: int) -> None:
        self.index = index
        self.lib: ctypes.CDLL | None = None
        self.handle = ctypes.c_void_p()
        self.name = ""
        self.active = False

    @staticmethod
    def _load() -> ctypes.CDLL | None:
        root = os.environ.get("SystemRoot", r"C:\Windows")
        candidates = (
            os.path.join(root, "System32", "nvml.dll"),
            r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll",
        )
        path = next((p for p in candidates if os.path.exists(p)), None)
        if path is None:
            return None
        lib = ctypes.CDLL(path)
        vp, ui = ctypes.c_void_p, ctypes.c_uint
        prototypes = {
            "nvmlInit_v2": [],
            "nvmlShutdown": [],
            "nvmlDeviceGetHandleByIndex_v2": [ui, ctypes.POINTER(vp)],
            "nvmlDeviceGetName": [vp, ctypes.c_char_p, ui],
            "nvmlDeviceGetUtilizationRates": [vp, ctypes.POINTER(NvmlUtilization)],
            "nvmlDeviceGetTemperature": [vp, ctypes.c_int, ctypes.POINTER(ui)],
        }
        for name, argtypes in prototypes.items():
            func = getattr(lib, name)
            func.argtypes = argtypes
            func.restype = ctypes.c_int
        return lib

    def init(self) -> bool:
        """Initialise NVML et ouvre le GPU ; False si indisponible (pilote absent ou pas prêt)."""
        self.close()
        try:
            lib = self._load()
            if lib is None or lib.nvmlInit_v2() != NVML_SUCCESS:
                return False
            self.lib, self.active = lib, True
            handle = ctypes.c_void_p()
            if lib.nvmlDeviceGetHandleByIndex_v2(self.index, ctypes.byref(handle)) != NVML_SUCCESS:
                self.close()
                return False
            self.handle = handle
            buf = ctypes.create_string_buffer(96)
            if lib.nvmlDeviceGetName(handle, buf, len(buf)) == NVML_SUCCESS:
                name = buf.value.decode("utf-8", "replace")
                for prefix in ("NVIDIA ", "GeForce "):
                    name = name.removeprefix(prefix)
                self.name = name
            return True
        except (OSError, AttributeError):
            self.close()
            return False

    def read(self) -> tuple[int, int]:
        """Retourne (utilisation %, température °C) ; lève RuntimeError en cas d'échec."""
        if not self.active or self.lib is None:
            raise RuntimeError("NVML non initialisé")
        util = NvmlUtilization()
        temp = ctypes.c_uint()
        if self.lib.nvmlDeviceGetUtilizationRates(self.handle, ctypes.byref(util)) != NVML_SUCCESS:
            raise RuntimeError("lecture de l'utilisation impossible")
        if (
            self.lib.nvmlDeviceGetTemperature(self.handle, NVML_TEMPERATURE_GPU, ctypes.byref(temp))
            != NVML_SUCCESS
        ):
            raise RuntimeError("lecture de la température impossible")
        return int(util.gpu), int(temp.value)

    def close(self) -> None:
        if self.active and self.lib is not None:
            try:
                self.lib.nvmlShutdown()
            except OSError:
                pass
        self.lib = None
        self.active = False
        self.handle = ctypes.c_void_p()


class GpuWidget:
    """Fenêtre sans bordure : mini-graphe à gauche, nom et valeurs à droite."""

    def __init__(self, config: dict) -> None:
        self.config = config
        self.gpu = NvmlGpu(config["gpu_index"])
        self.history: deque[int] = deque([0] * HISTORY, maxlen=HISTORY)
        self.drag_origin: tuple[int, int, int, int] | None = None
        self.next_retry = 0.0
        self.after_id: str | None = None

        self.root = tk.Tk()
        self.root.title("GPU")
        self.root.overrideredirect(True)
        self.root.attributes("-topmost", config["topmost"])
        self.root.attributes("-alpha", ALPHA)
        self.root.configure(bg=BORDER)
        self.scale = self.root.winfo_fpixels("1i") / 96.0

        # Le fond de la racine sert de bordure de 1 px autour du cadre intérieur
        inner = tk.Frame(self.root, bg=BG)
        inner.pack(padx=self.px(1), pady=self.px(1))

        self.sw, self.sh = self.px(SPARK_W), self.px(SPARK_H)
        self.canvas = tk.Canvas(
            inner, width=self.sw, height=self.sh, bg=BG, highlightthickness=0, bd=0
        )
        self.canvas.grid(row=0, column=0, rowspan=3, padx=(self.px(8), self.px(10)), pady=self.px(8))

        title_font = tkfont.Font(family="Segoe UI", size=11, weight="bold")
        small_font = tkfont.Font(family="Segoe UI", size=9)
        self.title_label = tk.Label(inner, text="GPU", fg=TEXT_MAIN, bg=BG, font=title_font, anchor="w")
        self.name_label = tk.Label(inner, text="NVIDIA", fg=TEXT_DIM, bg=BG, font=small_font, anchor="w")
        self.value_label = tk.Label(inner, text="indisponible", fg=TEXT_DIM, bg=BG, font=small_font, anchor="w")
        for row, label in enumerate((self.title_label, self.name_label, self.value_label)):
            label.grid(row=row, column=1, sticky="w", padx=(0, self.px(12)))
        # Largeur fixe de la colonne texte : évite que la fenêtre « respire » à chaque mise à jour
        widest = max(small_font.measure(t) for t in (f"100{NBSP}% (100{NBSP}°C)", "indisponible"))
        inner.grid_columnconfigure(1, minsize=widest)

        self.topmost_var = tk.BooleanVar(value=config["topmost"])
        self.menu = tk.Menu(self.root, tearoff=0)
        self.menu.add_checkbutton(
            label="Toujours au premier plan", variable=self.topmost_var, command=self.toggle_topmost
        )
        self.menu.add_separator()
        self.menu.add_command(label="Quitter", command=self.quit)

        # Liaisons sur la racine seulement : les événements des enfants y remontent (bindtags)
        self.root.bind("<ButtonPress-1>", self.begin_drag)
        self.root.bind("<B1-Motion>", self.drag)
        self.root.bind("<ButtonRelease-1>", self.end_drag)
        self.root.bind("<Button-3>", self.show_menu)

        self.root.update_idletasks()
        self.place_window()
        self.draw_sparkline()
        self.sample()

    def px(self, value: float) -> int:
        """Convertit des pixels « 100 % » en pixels réels selon le DPI."""
        return max(1, round(value * self.scale))

    def place_window(self) -> None:
        """Restaure la position en la ramenant dans le bureau virtuel (multi-écrans)."""
        width, height = self.root.winfo_reqwidth(), self.root.winfo_reqheight()
        try:
            metrics = ctypes.windll.user32.GetSystemMetrics
            left, top, area_w, area_h = metrics(76), metrics(77), metrics(78), metrics(79)
        except (OSError, AttributeError):
            left, top = 0, 0
            area_w, area_h = self.root.winfo_screenwidth(), self.root.winfo_screenheight()
        if self.config["x"] is None or self.config["y"] is None:
            # Par défaut : coin supérieur droit de l'écran principal
            x = self.root.winfo_screenwidth() - width - self.px(16)
            y = self.px(16)
        else:
            x, y = self.config["x"], self.config["y"]
        x = max(left, min(x, left + max(0, area_w - width)))
        y = max(top, min(y, top + max(0, area_h - height)))
        self.root.geometry(f"+{x}+{y}")

    def draw_sparkline(self) -> None:
        c, w, h = self.canvas, self.sw, self.sh
        c.delete("all")
        step = (w - 1) / (HISTORY - 1)
        points: list[float] = []
        for i, value in enumerate(self.history):
            points += (i * step, (h - 1) - max(0, min(100, value)) / 100 * (h - 1))
        c.create_polygon(0, h - 1, *points, w - 1, h - 1, fill=SPARK_FILL, outline="")
        c.create_line(*points, fill=SPARK_LINE, width=self.px(1))
        c.create_rectangle(0, 0, w - 1, h - 1, outline=SPARK_BORDER)

    def sample(self) -> None:
        """Lecture périodique ; tente de réinitialiser NVML toutes les 5 s s'il est indisponible."""
        now = time.monotonic()
        if not self.gpu.active and now >= self.next_retry:
            if self.gpu.init():
                self.name_label.config(text=self.gpu.name or "NVIDIA")
            else:
                self.next_retry = now + RETRY_S
        value = 0
        if self.gpu.active:
            try:
                value, temp = self.gpu.read()
                self.value_label.config(text=f"{value}{NBSP}% ({temp}{NBSP}°C)")
            except (RuntimeError, OSError):
                # Pilote redémarré, TDR... : on repart sur une réinitialisation différée
                self.gpu.close()
                self.next_retry = now + RETRY_S
                value = 0
        if not self.gpu.active:
            self.value_label.config(text="indisponible")
        self.history.append(value)
        self.draw_sparkline()
        self.after_id = self.root.after(SAMPLE_MS, self.sample)

    def begin_drag(self, event: tk.Event) -> None:
        if isinstance(event.widget, tk.Menu):
            return
        self.drag_origin = (event.x_root, event.y_root, self.root.winfo_x(), self.root.winfo_y())

    def drag(self, event: tk.Event) -> None:
        if self.drag_origin is None:
            return
        start_x, start_y, win_x, win_y = self.drag_origin
        self.root.geometry(f"+{win_x + event.x_root - start_x}+{win_y + event.y_root - start_y}")

    def end_drag(self, _event: tk.Event) -> None:
        if self.drag_origin is not None:
            self.drag_origin = None
            self.save_config()

    def show_menu(self, event: tk.Event) -> None:
        try:
            self.menu.tk_popup(event.x_root, event.y_root)
        finally:
            self.menu.grab_release()

    def toggle_topmost(self) -> None:
        value = bool(self.topmost_var.get())
        self.root.attributes("-topmost", value)
        self.config["topmost"] = value
        self.save_config()

    def save_config(self) -> None:
        """Écriture atomique (fichier temporaire puis remplacement)."""
        self.config["x"], self.config["y"] = self.root.winfo_x(), self.root.winfo_y()
        tmp_path = CONFIG_PATH + ".tmp"
        try:
            with open(tmp_path, "w", encoding="utf-8") as fh:
                json.dump(self.config, fh, indent=2)
            os.replace(tmp_path, CONFIG_PATH)
        except OSError:
            pass

    def quit(self) -> None:
        if self.after_id is not None:
            self.root.after_cancel(self.after_id)
        self.save_config()
        self.gpu.close()
        self.root.destroy()

    def run(self) -> None:
        self.root.mainloop()


def load_config() -> dict:
    """Charge gpu_widget.json en tolérant un fichier absent ou corrompu."""
    config = dict(DEFAULT_CONFIG)
    try:
        with open(CONFIG_PATH, encoding="utf-8") as fh:
            data = json.load(fh)
        if isinstance(data, dict):
            config.update({k: data[k] for k in DEFAULT_CONFIG if k in data})
    except (OSError, ValueError):
        pass
    index = config["gpu_index"]
    if isinstance(index, bool) or not isinstance(index, int) or index < 0:
        config["gpu_index"] = 0
    if not isinstance(config["topmost"], bool):
        config["topmost"] = True
    for key in ("x", "y"):
        if config[key] is not None:
            try:
                config[key] = int(config[key])
            except (TypeError, ValueError):
                config[key] = None
    return config


def set_dpi_awareness() -> None:
    """Rend le process DPI-aware pour un rendu net à 125/150 % (avant de créer Tk)."""
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(2)
    except (OSError, AttributeError):
        try:
            ctypes.windll.user32.SetProcessDPIAware()
        except (OSError, AttributeError):
            pass


def main() -> None:
    set_dpi_awareness()
    # Instance unique : un second lancement (raccourci + manuel) sort sans rien faire
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.CreateMutexW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR]
    kernel32.CreateMutexW.restype = wintypes.HANDLE
    mutex = kernel32.CreateMutexW(None, False, MUTEX_NAME)
    if ctypes.get_last_error() == ERROR_ALREADY_EXISTS:
        return
    GpuWidget(load_config()).run()
    del mutex  # le handle reste ouvert pendant toute la durée de vie du widget


def log_exception() -> None:
    """Sous pythonw il n'y a pas de console : on journalise les erreurs fatales."""
    try:
        with open(LOG_PATH, "a", encoding="utf-8") as log:
            log.write(f"\n[{time.strftime('%Y-%m-%d %H:%M:%S')}]\n")
            traceback.print_exc(file=log)
    except OSError:
        pass


if __name__ == "__main__":
    try:
        main()
    except Exception:
        log_exception()

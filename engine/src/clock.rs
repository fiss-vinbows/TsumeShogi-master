//! 経過時間の計測。Windows 実行版は OS の時計、WebAssembly 版はブラウザの時計を使う。

#[cfg(not(target_arch = "wasm32"))]
pub struct Clock(std::time::Instant);

#[cfg(not(target_arch = "wasm32"))]
impl Clock {
    pub fn start() -> Clock {
        Clock(std::time::Instant::now())
    }
    pub fn elapsed_seconds(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
extern "C" {
    /// JavaScript 側から渡す現在時刻（ミリ秒、performance.now()）。
    fn tsume_now_ms() -> f64;
}

#[cfg(target_arch = "wasm32")]
pub struct Clock(f64);

#[cfg(target_arch = "wasm32")]
impl Clock {
    pub fn start() -> Clock {
        Clock(unsafe { tsume_now_ms() })
    }
    pub fn elapsed_seconds(&self) -> f64 {
        (unsafe { tsume_now_ms() } - self.0) / 1000.0
    }
}

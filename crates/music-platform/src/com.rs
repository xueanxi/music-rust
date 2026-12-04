//! Balanced COM apartment initialization for one shell call.
//!
//! `CoInitializeEx` is refcounted per thread: every successful call (including
//! `S_FALSE`, meaning "already initialized in this mode") needs a matching
//! `CoUninitialize`. A thread already living in another apartment returns
//! `RPC_E_CHANGED_MODE`; the shell call can still run there, but we must not
//! uninitialize an apartment we do not own.

use tracing::{debug, warn};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

pub(crate) struct ComApartment {
    owned: bool,
}

impl ComApartment {
    pub(crate) fn init() -> Option<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            return Some(Self { owned: true });
        }
        if hr == RPC_E_CHANGED_MODE {
            debug!("COM already initialized in a different apartment");
            return Some(Self { owned: false });
        }
        warn!(hresult = ?hr, "CoInitializeEx failed");
        None
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owned {
            unsafe { CoUninitialize() };
        }
    }
}

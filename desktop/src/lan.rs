use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tetituts::discovery::{DiscoveredPeer, DiscoveryChange, LanBrowser};

#[derive(Default, Clone)]
pub struct LanRuntime {
    browse: Arc<Mutex<Option<Browse>>>,
}

struct Browse {
    browser: LanBrowser,
    peers: BTreeMap<String, DiscoveredPeer>,
}

#[derive(Serialize)]
pub struct Candidate {
    name: String,
    addresses: Vec<String>,
}

#[tauri::command]
pub async fn lan_devices(
    state: tauri::State<'_, LanRuntime>,
    enabled: bool,
) -> Result<Vec<Candidate>, String> {
    let runtime = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut slot = runtime
            .browse
            .lock()
            .map_err(|_| "Discovery LAN tidak tersedia.")?;
        if !enabled {
            if let Some(browse) = slot.take() {
                browse.browser.stop().map_err(|error| error.to_string())?;
            }
            return Ok(Vec::new());
        }
        if slot.is_none() {
            let browser = LanBrowser::start().map_err(|error| error.to_string())?;
            *slot = Some(Browse {
                browser,
                peers: BTreeMap::new(),
            });
        }
        let browse = slot.as_mut().expect("initialized browser");
        for _ in 0..32 {
            match browse.browser.poll() {
                Ok(Some(DiscoveryChange::Upsert(peer))) => {
                    if browse.peers.len() < 64 || browse.peers.contains_key(&peer.fullname) {
                        browse.peers.insert(peer.fullname.clone(), peer);
                    }
                }
                Ok(Some(DiscoveryChange::Removed(fullname))) => {
                    browse.peers.remove(&fullname);
                }
                Ok(None) => break,
                Err(error) => {
                    *slot = None;
                    return Err(error.to_string());
                }
            }
        }
        Ok(browse
            .peers
            .values()
            .map(|peer| Candidate {
                name: peer.name.clone(),
                addresses: peer.addresses.iter().map(ToString::to_string).collect(),
            })
            .collect())
    })
    .await
    .map_err(|error| error.to_string())?
}

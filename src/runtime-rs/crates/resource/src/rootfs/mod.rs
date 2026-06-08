// Copyright (c) 2019-2022 Alibaba Cloud
// Copyright (c) 2019-2022 Ant Group
//
// SPDX-License-Identifier: Apache-2.0
//

mod nydus_rootfs;
mod share_fs_rootfs;
use agent::Storage;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use kata_types::mount::Mount;
mod block_rootfs;
mod erofs_rootfs;
pub mod virtual_volume;

use hypervisor::{device::device_manager::DeviceManager, Hypervisor};
use virtual_volume::{is_kata_virtual_volume, VirtualVolume};

use std::{collections::HashMap, sync::Arc, vec::Vec};
use tokio::sync::RwLock;

use self::{
    block_rootfs::is_block_rootfs, erofs_rootfs::ErofsMultiLayerRootfs,
    nydus_rootfs::NYDUS_ROOTFS_TYPE,
};
use crate::rootfs::erofs_rootfs::is_erofs_multi_layer;
use crate::share_fs::{NydusShareFs, ShareFs};
use oci_spec::runtime as oci;

const ROOTFS: &str = "rootfs";
pub const HYBRID_ROOTFS_LOWER_DIR: &str = "rootfs_lower";
const TYPE_OVERLAY_FS: &str = "overlay";

#[async_trait]
pub trait Rootfs: Send + Sync {
    async fn get_guest_rootfs_path(&self) -> Result<String>;
    async fn get_rootfs_mount(&self) -> Result<Vec<oci::Mount>>;
    async fn get_storage(&self) -> Option<Vec<Storage>>;
    async fn cleanup(&self, device_manager: &RwLock<DeviceManager>) -> Result<()>;
    async fn get_device_id(&self) -> Result<Option<String>>;
}

#[derive(Default)]
struct RootFsResourceInner {
    rootfs: Vec<Arc<dyn Rootfs>>,
    // promptql V2: runner block device per container id, returned by
    // node-agent's prepare. The container manager mounts it read-only at
    // /opt/runner in the guest (see `promptql_runner_device`).
    promptql_runner_devices: HashMap<String, String>,
}

pub struct RootFsResource {
    inner: Arc<RwLock<RootFsResourceInner>>,
}

impl Default for RootFsResource {
    fn default() -> Self {
        Self::new()
    }
}

impl RootFsResource {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(RootFsResourceInner::default())),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn handler_rootfs(
        &self,
        share_fs: &Option<Arc<dyn ShareFs>>,
        nydus_share_fs: &Option<Arc<dyn NydusShareFs>>,
        device_manager: &RwLock<DeviceManager>,
        h: &dyn Hypervisor,
        sid: &str,
        cid: &str,
        root: &oci::Root,
        bundle_path: &str,
        rootfs_mounts: &[Mount],
        annotations: &HashMap<String, String>,
    ) -> Result<Arc<dyn Rootfs>> {
        // promptql V2: build-id-driven block-device rootfs override.
        // Skip for the pod's sandbox container (uses the standard pause
        // image) — only override for user containers. When the OCI spec
        // carries io.promptql.build-id, call node-agent via Unix-socket
        // HTTP to provision the lazy-pull sandbox; the returned device
        // path becomes our block rootfs.
        let is_sandbox_container = annotations
            .get("io.kubernetes.cri.container-type")
            .map(|s| s == "sandbox")
            .unwrap_or(false);
        if !is_sandbox_container {
            if let Some(build_id) = annotations.get("io.promptql.build-id") {
                info!(sl!(), "rootfs from build-id: {}", build_id);
                let prepared = promptql_prepare_sandbox(sid, annotations)
                    .await
                    .context("call node-agent prepare-sandbox")?;
                // Stash the runner block device (if any) for the container
                // manager to mount read-only at /opt/runner.
                if !prepared.runner_block_device.is_empty() {
                    self.inner
                        .write()
                        .await
                        .promptql_runner_devices
                        .insert(cid.to_string(), prepared.runner_block_device.clone());
                }
                let block_device_path = prepared.rootfs_block_device.clone();
                let synth_mount = Mount {
                    source: prepared.rootfs_block_device,
                    destination: std::path::PathBuf::from("/"),
                    fs_type: "ext4".to_string(),
                    options: vec![],
                    ..Default::default()
                };
                if let Some((dev_id, mut layer)) = block_rootfs::is_block_rootfs(&synth_mount) {
                    // Retain the host device path: BlockRootfs uses it as
                    // BlockConfig.path_on_host, which the device_manager keys on
                    // (find_device). On aarch64 we cold-plugged this same device
                    // before start_vm (ResourceConfig::PromptqlRootfs), so this
                    // resolves to the existing device — no hot-plug (which the
                    // guest can't enumerate without ACPI). On amd64 (no
                    // cold-plug) find_device misses and it hot-plugs as before.
                    layer.source = block_device_path;
                    let block_rootfs: Arc<dyn Rootfs> = Arc::new(
                        block_rootfs::BlockRootfs::new(device_manager, sid, cid, dev_id, &layer)
                            .await
                            .context("new block rootfs from build-id")?,
                    );
                    let mut inner = self.inner.write().await;
                    inner.rootfs.push(block_rootfs.clone());
                    return Ok(block_rootfs);
                }
                return Err(anyhow!(
                    "node-agent returned {} but path is not a block device",
                    synth_mount.source
                ));
            }
        }

        match rootfs_mounts {
            // if rootfs_mounts is empty
            [] => {
                if let Some(share_fs) = share_fs {
                    // handle share fs rootfs
                    Ok(Arc::new(
                        share_fs_rootfs::ShareFsRootfs::new(
                            share_fs,
                            cid,
                            root.path().display().to_string().as_str(),
                            None,
                        )
                        .await
                        .context("new share fs rootfs")?,
                    ))
                } else {
                    Err(anyhow!("share fs is unavailable"))
                }
            }
            _ if is_erofs_multi_layer(rootfs_mounts) => {
                info!(
                    sl!(),
                    "handling multi-layer erofs rootfs with {} mounts",
                    rootfs_mounts.len()
                );

                let multi_layer =
                    ErofsMultiLayerRootfs::new(device_manager, sid, cid, rootfs_mounts, share_fs)
                        .await
                        .context("new multi-layer erofs rootfs")?;

                let ret = Arc::new(multi_layer);
                let mut inner = self.inner.write().await;
                inner.rootfs.push(ret.clone());
                Ok(ret)
            }
            _ if is_single_layer_rootfs(rootfs_mounts) => {
                // Safe as single_layer_rootfs must have one layer
                let layer = &rootfs_mounts[0];
                let mut inner = self.inner.write().await;

                if is_guest_pull_volume(share_fs, layer) {
                    let mount_options = layer.options.clone();
                    let virtual_volume: Arc<dyn Rootfs> = Arc::new(
                        VirtualVolume::new(cid, annotations, mount_options.to_vec())
                            .await
                            .context("kata virtual volume failed.")?,
                    );
                    return Ok(virtual_volume);
                }

                let rootfs = if let Some((dev_id, layer)) = is_block_rootfs(layer) {
                    // handle block rootfs
                    info!(sl!(), "block device: {}", dev_id);
                    let block_rootfs: Arc<dyn Rootfs> = Arc::new(
                        block_rootfs::BlockRootfs::new(device_manager, sid, cid, dev_id, &layer)
                            .await
                            .context("new block rootfs")?,
                    );
                    Ok(block_rootfs)
                } else if let Some(share_fs) = share_fs {
                    // handle nydus rootfs (unified implementation for both inline and standalone modes)
                    let share_rootfs: Arc<dyn Rootfs> = if layer.fs_type == NYDUS_ROOTFS_TYPE {
                        Arc::new(
                            nydus_rootfs::NydusRootfs::new(
                                device_manager,
                                share_fs,
                                nydus_share_fs,
                                h,
                                sid,
                                cid,
                                layer,
                            )
                            .await
                            .context("new nydus rootfs")?,
                        )
                    }
                    // handle sharefs rootfs
                    else {
                        Arc::new(
                            share_fs_rootfs::ShareFsRootfs::new(
                                share_fs,
                                cid,
                                bundle_path,
                                Some(layer),
                            )
                            .await
                            .context("new share fs rootfs")?,
                        )
                    };
                    Ok(share_rootfs)
                } else {
                    Err(anyhow!("unsupported rootfs {:?}", &layer))
                }?;
                inner.rootfs.push(rootfs.clone());
                Ok(rootfs)
            }
            _ => Err(anyhow!(
                "unsupported rootfs mounts count {}",
                rootfs_mounts.len()
            )),
        }
    }

    pub async fn dump(&self) {
        let inner = self.inner.read().await;
        for r in &inner.rootfs {
            info!(
                sl!(),
                "rootfs {:?}: count {}",
                r.get_guest_rootfs_path().await,
                Arc::strong_count(r)
            );
        }
    }

    /// promptql V2: the runner block device node-agent staged for `cid` (a host
    /// loop device backing the runner ext4), if any. The container manager
    /// mounts it read-only at /opt/runner in the guest.
    pub async fn promptql_runner_device(&self, cid: &str) -> Option<String> {
        self.inner
            .read()
            .await
            .promptql_runner_devices
            .get(cid)
            .cloned()
    }
}

fn is_single_layer_rootfs(rootfs_mounts: &[Mount]) -> bool {
    rootfs_mounts.len() == 1
}

pub fn is_guest_pull_volume(
    share_fs: &Option<Arc<dyn ShareFs>>,
    m: &kata_types::mount::Mount,
) -> bool {
    share_fs.is_none() && is_kata_virtual_volume(m)
}

// ===== promptql V2: gRPC (tonic) client to node-agent over a Unix socket =====
//
// node-agent serves the `NodeAgentControl` gRPC service on
// /run/promptql/agent.sock and provisions a lazy-pull sandbox: it spawns
// snap-server, attaches /dev/nbdN via NBD netlink, and returns the device
// path. We call it directly from the kata-shim (no NRI plugin), so the
// integration surface is just one annotation (io.promptql.build-id).

/// Generated node-agent gRPC bindings (client only — see build.rs).
mod nodeagent_pb {
    tonic::include_proto!("promptql.nodeagent.v1");
}

use nodeagent_pb::node_agent_control_client::NodeAgentControlClient;

const PROMPTQL_AGENT_SOCKET: &str = "/run/promptql/agent.sock";

/// Build a tonic channel that dials the node-agent Unix socket. The HTTP
/// authority is a placeholder (overridden by the custom connector).
async fn promptql_channel() -> Result<tonic::transport::Channel> {
    use hyper_util::rt::TokioIo;
    use tokio::net::UnixStream;
    use tonic::transport::{Endpoint, Uri};
    use tower::service_fn;

    Endpoint::try_from("http://node-agent.invalid")?
        .connect_with_connector(service_fn(|_: Uri| async {
            let stream = UnixStream::connect(PROMPTQL_AGENT_SOCKET).await?;
            Ok::<_, std::io::Error>(TokioIo::new(stream))
        }))
        .await
        .map_err(|e| anyhow!("connect {}: {}", PROMPTQL_AGENT_SOCKET, e))
}

/// Block devices node-agent provisioned for a sandbox: the rootfs (always) and
/// optionally the runner (mounted RO at /opt/runner by the container manager).
pub(crate) struct PromptqlDevices {
    pub(crate) rootfs_block_device: String,
    pub(crate) runner_block_device: String,
}

pub(crate) async fn promptql_prepare_sandbox(
    sid: &str,
    annotations: &HashMap<String, String>,
) -> Result<PromptqlDevices> {
    let channel = promptql_channel().await?;
    let mut client = NodeAgentControlClient::new(channel);
    // Forward every io.promptql.* annotation: build-id (rootfs), sandbox-id
    // (node-agent's broker-addressing key), and peer-endpoint (resume
    // peer-fetch). node-agent ignores any it doesn't recognise.
    let fwd: HashMap<String, String> = annotations
        .iter()
        .filter(|(k, _)| k.starts_with("io.promptql."))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let resp = client
        .prepare_sandbox(nodeagent_pb::PrepareSandboxRequest {
            pod_id: sid.to_string(),
            pod_name: sid.to_string(),
            pod_namespace: "default".to_string(),
            annotations: fwd,
            kata_sandbox_path: format!("/run/kata/{sid}"),
        })
        .await
        .map_err(|e| anyhow!("node-agent prepare_sandbox: {}", e))?
        .into_inner();
    if resp.rootfs_block_device.is_empty() {
        return Err(anyhow!("node-agent returned empty rootfs_block_device"));
    }
    Ok(PromptqlDevices {
        rootfs_block_device: resp.rootfs_block_device,
        runner_block_device: resp.runner_block_device,
    })
}

/// Best-effort teardown call to node-agent. Idempotent on the server side,
/// so safe to call for every sandbox shutdown regardless of whether promptql
/// was involved.
pub async fn promptql_teardown_sandbox(sid: &str) {
    let channel = match promptql_channel().await {
        Ok(c) => c,
        Err(_) => return,
    };
    let mut client = NodeAgentControlClient::new(channel);
    let _ = client
        .teardown_sandbox(nodeagent_pb::TeardownSandboxRequest {
            pod_id: sid.to_string(),
        })
        .await;
}

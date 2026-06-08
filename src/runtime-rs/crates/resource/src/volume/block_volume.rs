// Copyright (c) 2019-2022 Alibaba Cloud
// Copyright (c) 2019-2022 Ant Group
//
// SPDX-License-Identifier: Apache-2.0
//

use super::Volume;
use crate::volume::utils::{
    handle_block_volume, is_block_device_readonly, DEFAULT_VOLUME_FS_TYPE, KATA_MOUNT_BIND_TYPE,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use hypervisor::{
    device::{
        device_manager::{do_handle_device, get_block_device_info, DeviceManager},
        DeviceConfig,
    },
    BlockConfig, BlockDeviceAio,
};
use kata_sys_util::mount::get_mount_path;
use nix::sys::{stat, stat::SFlag};
use oci_spec::runtime as oci;
use tokio::sync::RwLock;

/// Namespaced mount option that overrides the guest mount filesystem type for a
/// block volume (default ext4). The promptql runner mount sets this to
/// `squashfs`; it is stripped before the mount reaches the guest.
const KATA_VOLUME_FS_TYPE_OPT: &str = "io.katacontainers.volume.fs-type=";

#[derive(Clone)]
pub(crate) struct BlockVolume {
    storage: Option<agent::Storage>,
    mount: oci::Mount,
    device_id: String,
}

/// BlockVolume for bind-mount block volume
impl BlockVolume {
    pub(crate) async fn new(
        d: &RwLock<DeviceManager>,
        m: &oci::Mount,
        read_only: bool,
        sid: &str,
    ) -> Result<Self> {
        let mnt_src = match m.source() {
            Some(path) => path,
            None => return Err(anyhow!("mount source path is empty")),
        };

        let blkdev_info = get_block_device_info(d).await;
        let fstat = stat::stat(mnt_src).context(format!("stat {}", mnt_src.display()))?;

        // Honor the host block device's own read-only flag in addition to the
        // mount-derived intent, so a device marked read-only on the host is
        // exposed read-only to the guest.
        let read_only = read_only
            || is_block_device_readonly(mnt_src).unwrap_or_else(|e| {
                warn!(
                    sl!(),
                    "could not query block device read-only flag for {}: {:?}",
                    mnt_src.display(),
                    e
                );
                false
            });

        let block_device_config = BlockConfig {
            major: stat::major(fstat.st_rdev) as i64,
            minor: stat::minor(fstat.st_rdev) as i64,
            // Key the device on its host path so it dedups (find_device) onto a
            // device already attached at the same path — e.g. the runner block
            // device which on aarch64 is cold-plugged into the boot VmConfig
            // (promptql cold-plug); otherwise this would hot-plug a duplicate.
            // (Read-only sharing of the runner squashfs across VMs is handled by
            // the upstream `is_readonly` propagation below.)
            path_on_host: mnt_src.display().to_string(),
            is_readonly: read_only,
            driver_option: blkdev_info.block_device_driver,
            blkdev_aio: BlockDeviceAio::new(&blkdev_info.block_device_aio),
            num_queues: blkdev_info.num_queues,
            queue_size: blkdev_info.queue_size,
            logical_sector_size: blkdev_info.block_device_logical_sector_size,
            physical_sector_size: blkdev_info.block_device_physical_sector_size,
            ..Default::default()
        };

        // create and insert block device into Kata VM
        let device_info = do_handle_device(d, &DeviceConfig::BlockCfg(block_device_config.clone()))
            .await
            .context("do handle device failed.")?;

        // Per-mount fs type override (e.g. squashfs for a read-only runner
        // image) via a namespaced option; default ext4 for ordinary block PVs.
        // Strip the option from the mount so it never reaches the guest mount.
        let opts = m.options().clone().unwrap_or_default();
        let fstype = opts
            .iter()
            .find_map(|o| o.strip_prefix(KATA_VOLUME_FS_TYPE_OPT).map(str::to_string))
            .unwrap_or_else(|| DEFAULT_VOLUME_FS_TYPE.to_string());
        let m_clean = if opts.iter().any(|o| o.starts_with(KATA_VOLUME_FS_TYPE_OPT)) {
            let mut c = m.clone();
            c.set_options(Some(
                opts.into_iter()
                    .filter(|o| !o.starts_with(KATA_VOLUME_FS_TYPE_OPT))
                    .collect(),
            ));
            c
        } else {
            m.clone()
        };

        let block_volume = handle_block_volume(device_info, &m_clean, read_only, sid, &fstype)
            .await
            .context("do handle block volume failed")?;

        Ok(Self {
            storage: Some(block_volume.0),
            mount: block_volume.1,
            device_id: block_volume.2,
        })
    }
}

#[async_trait]
impl Volume for BlockVolume {
    fn get_volume_mount(&self) -> Result<Vec<oci::Mount>> {
        Ok(vec![self.mount.clone()])
    }

    fn get_storage(&self) -> Result<Vec<agent::Storage>> {
        let s = if let Some(s) = self.storage.as_ref() {
            vec![s.clone()]
        } else {
            vec![]
        };

        Ok(s)
    }

    async fn cleanup(&self, device_manager: &RwLock<DeviceManager>) -> Result<()> {
        device_manager
            .write()
            .await
            .try_remove_device(&self.device_id)
            .await
    }

    fn get_device_id(&self) -> Result<Option<String>> {
        Ok(Some(self.device_id.clone()))
    }
}

pub(crate) fn is_block_volume(m: &oci::Mount) -> bool {
    let mnt_type: Option<String> = m.typ().clone();

    if mnt_type.clone().is_none() || mnt_type.unwrap().as_str() != KATA_MOUNT_BIND_TYPE {
        return false;
    }

    match stat::stat(get_mount_path(m.source()).as_str()) {
        Ok(fstat) => SFlag::from_bits_truncate(fstat.st_mode) == SFlag::S_IFBLK,
        Err(_) => false,
    }
}

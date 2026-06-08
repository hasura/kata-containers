// Copyright (c) 2019-2022 Alibaba Cloud
// Copyright (c) 2019-2022 Ant Group
//
// SPDX-License-Identifier: Apache-2.0
//

#[macro_use]
extern crate lazy_static;

#[macro_use]
extern crate slog;

logging::logger_with_subsystem!(sl, "resource");

pub mod cgroups;
pub mod manager;
mod manager_inner;
pub mod network;
pub mod resource_persist;
use hypervisor::{
    vfio_device::VfioDeviceBase, BlockConfig, HybridVsockConfig, PortDeviceConfig,
    ProtectionDeviceConfig, VsockConfig,
};
use network::NetworkConfig;
pub mod rootfs;
pub mod share_fs;
pub mod volume;
pub use manager::ResourceManager;
pub mod cdi_devices;
pub mod coco_data;
pub mod cpu_mem;

use kata_types::config::hypervisor::SharedFsInfo;

#[derive(Debug)]
pub enum ResourceConfig {
    Network(NetworkConfig),
    ShareFs(SharedFsInfo),
    VmRootfs(BlockConfig),
    HybridVsock(HybridVsockConfig),
    Vsock(VsockConfig),
    Protection(ProtectionDeviceConfig),
    VfioDeviceModern(VfioDeviceBase),
    PortDevice(PortDeviceConfig),
    InitData(BlockConfig),
    // promptql V2: cold-plug the build-id rootfs block device BEFORE start_vm.
    // We boot the guest kernel directly (firmware = ""), so on aarch64 there is
    // no ACPI GED and CLH PCI hot-plug is never surfaced to the guest; attaching
    // the device pre-boot makes the guest enumerate it in the boot PCI scan. The
    // user container's BlockRootfs then dedups on path_on_host and references
    // this same device instead of hot-plugging it.
    PromptqlRootfs(BlockConfig),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResourceUpdateOp {
    Add,
    Del,
    Update,
}

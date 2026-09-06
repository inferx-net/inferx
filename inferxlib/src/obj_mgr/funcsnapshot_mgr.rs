use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::common::*;
use crate::data_obj::{DataObject, DataObjectMgr};
use crate::obj_mgr::pod_mgr::RuntimeType;
use crate::resource::{GPUResource, Resources, Standby, StandbyType, DEFAULT_PARALLEL_LEVEL};

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct SnapshotInfo {
    pub hostMemSize: u64,
    pub processCheckpointSize: u64,
    pub fatbinSize: u64,
    pub gpuMemSizes: BTreeMap<i32, u64>,
    pub standby: Standby,

    #[serde(default)]
    pub containerImage: String,
}

pub const ONE_GB: u64 = 1 << 30;

impl SnapshotInfo {
    pub fn SnapshotStandyInfo(&self) -> SnapshotStandyInfo {
        let mut gpu = 0;
        for (_, size) in &self.gpuMemSizes {
            gpu += *size;
        }
        return SnapshotStandyInfo {
            pageable: self.processCheckpointSize,
            gpu: gpu,
            pinned: self.hostMemSize,
        };
    }

    pub fn StandyCacheMemory(&self) -> u64 {
        let mut cacheMemory = 0;
        // if self.standby.gpuMem == StandbyType::Mem {
        //     for (_, size) in &self.gpuMemSizes {
        //         cacheMemory += (*size + ONE_GB - 1) / ONE_GB * 1024;
        //     }
        // }

        if self.standby.pinndMem == StandbyType::Mem {
            cacheMemory += (self.hostMemSize + ONE_GB - 1) / ONE_GB * 1024;
        }

        return cacheMemory;
    }

    pub fn ReadyCacheMemory(&self) -> u64 {
        // the cudahostmemory will be keep in cache memory when in ready state
        let cacheMemory = (self.hostMemSize + ONE_GB - 1) / ONE_GB * 1024;
        return cacheMemory;
    }

    pub fn StandbyMemory(&self) -> u64 {
        let mut memory = 0;

        if self.standby.PageableMem() == StandbyType::Mem {
            memory += (self.processCheckpointSize + ONE_GB - 1) / ONE_GB * 1024;
        }

        return memory;
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct SnapshotStandyInfo {
    pub pageable: u64,
    pub pinned: u64,
    pub gpu: u64,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Default, Clone)]
pub struct SnapshotMeta {
    pub imagename: String,
    pub buildId: Vec<u8>,
}

impl SnapshotMeta {
    pub fn Load(root: &str) -> Result<Self> {
        let path = format!("{}/{}", root, "meta.data");
        let str: String = std::fs::read_to_string(path)?;
        let u = match serde_json::from_str(&str) {
            Ok(u) => u,
            Err(e) => {
                return Err(Error::CommonError(format!(
                    "SnapshotMeta load fail for {} with error {:?}",
                    root, e
                )));
            }
        };
        return Ok(u);
    }
}

/// CR-only restore metadata carried on the shared `snapshot` object. Resource
/// accounting is NOT here — `SnapshotInfo` is populated for CR too, so the
/// scheduler's per-state charges work with no CR branch.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct CrSnapshotInfo {
    pub checkpoint_tar: String,
    pub baked_ip: String,
    /// e.g. "0,1" — the template's TP width.
    pub gpu_map: String,
    pub funcspec_json: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ContainerSnapshot {
    pub funckey: String,
    pub nodename: String,
    pub state: SnapshotState,

    /// Routing discriminant only (`snapshot_allowed_on_node`). Old ixruntime
    /// rows and partially-republished state deserialize as `IxRuntime`.
    #[serde(default)]
    pub runtime: RuntimeType,

    pub meta: SnapshotMeta,
    pub info: SnapshotInfo,

    /// Present only for `runtime == CrRuntime`.
    #[serde(default)]
    pub cr: Option<CrSnapshotInfo>,
}

impl ContainerSnapshot {
    pub fn StandbyResource(&self) -> Resources {
        return Resources {
            cpu: 0,
            memory: self.info.StandbyMemory(),
            readyMemory: 0,
            cacheMemory: self.info.StandyCacheMemory(),
            gpu: GPUResource::default(),
        };
    }

    pub fn ReadyCacheMemory(&self) -> u64 {
        return self.info.ReadyCacheMemory();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Copy, PartialEq, Eq)]
pub enum SnapshotState {
    /// Snapshot data exists on disk, not loaded into GPU memory
    Available,
    /// Actively loading into GPU memory
    Loading,
    /// Loaded into GPU, ready for inference
    Ready,
}

impl Default for SnapshotState {
    fn default() -> Self {
        return Self::Available;
    }
}

impl ContainerSnapshot {
    pub const KEY: &'static str = "snapshot";
}

pub type FuncSnapshot = DataObject<ContainerSnapshot>;
pub type FuncSnapshotMgr = DataObjectMgr<ContainerSnapshot>;

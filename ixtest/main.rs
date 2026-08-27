#![allow(dead_code)]
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

use std::env;

use ixshare::na;
use ixshare::ixmeta;

fn usage() {
    eprintln!("Usage:");
    eprintln!("  ixtest <na_addr> create_func_pod [tenant] [namespace] [funcname] [id] [fprevision] [create_type] [funcspec_json] [gpu_map]");
    eprintln!("  ixtest <na_addr> list_pods [tenant] [namespace]");
    eprintln!("  ixtest <na_addr> get_pod [tenant] [namespace] [name]");
    eprintln!("  ixtest <na_addr> list_snapshot [tenant] [namespace]");
    eprintln!("  ixtest <na_addr> get_snapshot [tenant] [namespace] [name]");
    eprintln!("  ixtest <na_addr> read_pod_log [tenant] [namespace] [funcname] [fprevision] [id]");
    eprintln!("  ixtest <na_addr> remove_snapshot [funckey]");
    eprintln!("  ixtest <na_addr> resume_pod [podkey] [alloc_resources] [terminate_pods: 'funcname/id,funcname/id' or full pod refs]");
    eprintln!("  ixtest <na_addr> terminate_pod [tenant] [namespace] [funcname] [fprevision] [id]");
    eprintln!("  ixtest <na_addr> swapout_pod [podkey]");
    eprintln!("  ixtest <na_addr> watch [obj_type] [tenant] [namespace] [duration_secs]");
    eprintln!();
    eprintln!("  podkey: <tenant>/<namespace>/<funcname>/<fprevision>/<id>");
    eprintln!();
    eprintln!("  gpu_map: comma-separated vgpu->pgpu mapping, e.g. '1,0' to swap GPUs; empty for no migration");
    eprintln!("  create_func_pod [id]: use 'rand' (or empty) to auto-generate a random pod id");
}

fn extract_host(addr: &str) -> String {
    let stripped = addr.strip_prefix("http://").or_else(|| addr.strip_prefix("https://")).unwrap_or(addr);
    if let Some(colon) = stripped.find(':') {
        stripped[..colon].to_string()
    } else {
        stripped.to_string()
    }
}

/// Parse a podkey "<tenant>/<namespace>/<funcname>/<fprevision>/<id>" into its parts.
fn parse_podkey(podkey: &str) -> Result<(String, String, String, i64, String), String> {
    let parts: Vec<&str> = podkey.trim().split('/').collect();
    if parts.len() != 5 {
        return Err(format!(
            "invalid podkey {:?} (expected <tenant>/<namespace>/<funcname>/<fprevision>/<id>)",
            podkey
        ));
    }
    let fprevision: i64 = parts[3]
        .parse()
        .map_err(|_| format!("invalid fprevision in podkey {:?}", podkey))?;
    Ok((
        parts[0].to_string(),
        parts[1].to_string(),
        parts[2].to_string(),
        fprevision,
        parts[4].to_string(),
    ))
}

const STATE_SVC_PORT: u16 = 1236;
const NA_PORT: u16 = 1233;

/// Normalize the NA address so bare "$IP" works everywhere:
/// prepend a scheme and the default NA port when missing.
fn normalize_na_addr(addr: &str) -> String {
    let with_scheme = if addr.starts_with("http://") || addr.starts_with("https://") {
        addr.to_string()
    } else {
        format!("http://{}", addr)
    };
    let host_part = with_scheme
        .strip_prefix("http://")
        .or_else(|| with_scheme.strip_prefix("https://"))
        .unwrap_or(&with_scheme);
    if host_part.contains(':') {
        with_scheme
    } else {
        format!("{}:{}", with_scheme, NA_PORT)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    simple_logging::log_to_stderr(log::LevelFilter::Info);

    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        usage();
        std::process::exit(1);
    }

    let na_addr = &normalize_na_addr(&args[1]);
    let command = &args[2];

    match command.as_str() {
        "create_func_pod" => {
            let tenant = args.get(3).map(|s| s.as_str()).unwrap_or("public");
            let namespace = args.get(4).map(|s| s.as_str()).unwrap_or("default");
            let funcname = args.get(5).map(|s| s.as_str()).unwrap_or("test-func");
            let id_arg = args.get(6).map(|s| s.as_str()).unwrap_or("1");
            let id = if id_arg == "rand" || id_arg.is_empty() {
                let n: u64 = rand::random();
                format!("{}", n % 1000000)
            } else {
                id_arg.to_string()
            };
            let fprevision: i64 = args.get(7).map(|s| s.parse().unwrap_or(1)).unwrap_or(1);
            let create_type_str = args.get(8).map(|s| s.as_str()).unwrap_or("normal");
            let funcspec_path = args.get(9).map(|s| s.as_str());
            let cli_gpu_map = args.get(10).map(|s| s.as_str());

            let create_type = match create_type_str.to_lowercase().as_str() {
                "snapshot" => na::CreatePodType::Snapshot,
                "restore" => na::CreatePodType::Restore,
                _ => na::CreatePodType::Normal,
            };

            let funcspec_str = if let Some(path) = funcspec_path {
                if path.starts_with('{') {
                    path.to_string()
                } else {
                    std::fs::read_to_string(path)?
                }
            } else {
                serde_json::json!({
                    "image": "localhost/vllm/vllm-openai:v0.20.0-cu129",
                    "commands": [],
                    "envs": [],
                    "mounts": [],
                    "endpoint": {
                        "port": 8000,
                        "probe": "/health",
                        "schema": "http",
                        "probe_timeout": 1000,
                        "probetype": "Prompt"
                    },
                    "version": 1,
                    "model_type": "Public",
                    "entrypoint": [],
                    "resources": {
                        "CPU": 1000,
                        "Mem": 8000,
                        "ReadyMem": 0,
                        "CacheMem": 0,
                        "GPU": {
                            "Type": "",
                            "Count": 1,
                            "vRam": 0,
                            "contextCount": 1
                        }
                    },
                    "standby": {
                        "gpu": "File",
                        "pageable": "File",
                        "pinned": "File"
                    },
                    "sample_query": {
                        "apiType": "text2text",
                        "path": "/v1/completions",
                        "prompt": "Hello",
                        "body": {}
                    },
                    "policy": {"Obj": {}},
                    "mountfiles": []
                }).to_string()
            };

            let gpu_ids: Vec<i32> = {
                if let Some(gm) = cli_gpu_map {
                    gm.split(',')
                        .filter_map(|s| s.trim().parse::<i32>().ok())
                        .collect()
                } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&funcspec_str) {
                    v.get("gpumap").and_then(|x| x.as_str())
                        .map(|s| s.split(',')
                            .filter_map(|s| s.trim().parse::<i32>().ok())
                            .collect())
                        .unwrap_or_else(|| {
                            let count = v.get("resources")
                                .and_then(|r| r.get("GPU"))
                                .and_then(|g| g.get("Count"))
                                .and_then(|x| x.as_u64())
                                .map(|c| c as usize)
                                .unwrap_or(1);
                            (0..count as i32).collect()
                        })
                } else { vec![0] }
            };

            let gpu_map: serde_json::Map<String, serde_json::Value> = gpu_ids.iter()
                .map(|id| (id.to_string(), serde_json::json!({"contextCnt": 1, "slotCnt": 170, "ncclCnt": 1})))
                .collect();

            let alloc_resources = serde_json::json!({
                "nodename": "",
                "CPU": 1000,
                "Mem": 8000,
                "CacheMem": 0,
                "GPUType": "NVIDIA RTX A6000",
                "GPUs": {
                    "totalSlotCnt": 170,
                    "map": gpu_map.clone(),
                    "slotSize": 268435456
                },
                "MaxContextPerGPU": 1
            });

            let resource_quota = serde_json::json!({
                "nodename": "",
                "CPU": 1000,
                "Mem": 8000,
                "CacheMem": 0,
                "GPUType": "NVIDIA RTX A6000",
                "GPUs": {
                    "totalSlotCnt": 170,
                    "map": gpu_map,
                    "slotSize": 268435456
                },
                "MaxContextPerGPU": 1
            });

            let mut client =
                na::node_agent_service_client::NodeAgentServiceClient::connect(na_addr.to_string())
                    .await?;

            let request = tonic::Request::new(na::CreateFuncPodReq {
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                funcname: funcname.to_string(),
                fprevision: fprevision,
                id: id.to_string(),
                labels: Vec::new(),
                annotations: Vec::new(),
                create_type: create_type.into(),
                funcspec: funcspec_str,
                alloc_resources: alloc_resources.to_string(),
                resource_quota: resource_quota.to_string(),
                terminate_pods: Vec::new(),
            });

            println!("Sending CreateFuncPod to {} ...", na_addr);
            let response = client.create_func_pod(request).await?;
            let resp = response.into_inner();

            if resp.error.is_empty() {
                println!("Success! IP address: {}", resp.ipaddress);
            } else {
                println!("Error: {}", resp.error);
            }
        }
        "list_pods" => {
            let tenant = args.get(3).map(|s| s.as_str()).unwrap_or("");
            let namespace = args.get(4).map(|s| s.as_str()).unwrap_or("");

            let host = extract_host(na_addr);
            let state_svc_addr = format!("http://{}:{}", host, STATE_SVC_PORT);

            let mut client = ixmeta::ix_meta_service_client::IxMetaServiceClient::connect(state_svc_addr.clone())
                .await?;

            let request = tonic::Request::new(ixmeta::ListRequestMessage {
                obj_type: "pod".to_string(),
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                revision: 0,
                label_selector: String::new(),
                field_selector: String::new(),
            });

            println!("Listing pods from StateSvc at {} ...", state_svc_addr);
            let response = client.list(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else {
                // Snapshot registration records (create_type=Snapshot) are
                // checkpoint metadata, not pods; list them via list_snapshot.
                let pods: Vec<_> = resp
                    .objs
                    .iter()
                    .filter(|obj| {
                        let data: serde_json::Value = serde_json::from_str(&obj.data)
                            .unwrap_or(serde_json::json!({"raw": obj.data}));
                        data.get("spec")
                            .and_then(|s| s.get("create_type"))
                            .and_then(|c| c.as_str())
                            .unwrap_or("")
                            != "Snapshot"
                    })
                    .collect();
                println!("Found {} pod(s):", pods.len());
                for obj in &pods {
                    let data: serde_json::Value = serde_json::from_str(&obj.data).unwrap_or(serde_json::json!({"raw": obj.data}));
                    let state = data.get("status")
                        .and_then(|s| s.get("state"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("?");
                    let port = data.get("spec")
                        .and_then(|s| s.get("host_port"))
                        .and_then(|p| p.as_u64())
                        .unwrap_or(0);
                    let gpu = data.get("spec")
                        .and_then(|s| s.get("allocResources"))
                        .and_then(|r| r.get("GPUs"))
                        .and_then(|g| g.get("map"))
                        .and_then(|m| m.as_object())
                        .map(|m| {
                            let mut keys: Vec<String> = m.keys().cloned().collect();
                            keys.sort();
                            if keys.is_empty() { "-".to_string() } else { keys.join(",") }
                        })
                        .unwrap_or_else(|| "-".to_string());
                    let port_str = if port == 0 {
                        "-".to_string()
                    } else {
                        port.to_string()
                    };
                    println!("  {}  podstate={}  gpu={}  port={}", obj.name, state, gpu, port_str);
                }
            }
        }
        "get_pod" => {
            let tenant = args.get(3).map(|s| s.as_str()).unwrap_or("public");
            let namespace = args.get(4).map(|s| s.as_str()).unwrap_or("default");
            let name = args.get(5).map(|s| s.as_str()).unwrap_or("");

            if name.is_empty() {
                eprintln!("get_pod requires a pod name");
                std::process::exit(1);
            }

            let host = extract_host(na_addr);
            let state_svc_addr = format!("http://{}:{}", host, STATE_SVC_PORT);

            let mut client = ixmeta::ix_meta_service_client::IxMetaServiceClient::connect(state_svc_addr.clone())
                .await?;

            let request = tonic::Request::new(ixmeta::GetRequestMessage {
                obj_type: "pod".to_string(),
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                name: name.to_string(),
                revision: 0,
            });

            println!("Getting pod {}/{}/{} from StateSvc at {} ...", tenant, namespace, name, state_svc_addr);
            let response = client.get(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else if let Some(obj) = resp.obj {
                let data: serde_json::Value = serde_json::from_str(&obj.data).unwrap_or(serde_json::json!({"raw": obj.data}));
                println!("{}", serde_json::to_string_pretty(&data).unwrap_or(obj.data));
            } else {
                println!("Pod not found");
            }
        }
        "list_snapshot" => {
            let tenant = args.get(3).map(|s| s.as_str()).unwrap_or("");
            let namespace = args.get(4).map(|s| s.as_str()).unwrap_or("");

            let host = extract_host(na_addr);
            let state_svc_addr = format!("http://{}:{}", host, STATE_SVC_PORT);

            let mut client = ixmeta::ix_meta_service_client::IxMetaServiceClient::connect(state_svc_addr.clone())
                .await?;

            let request = tonic::Request::new(ixmeta::ListRequestMessage {
                obj_type: "pod".to_string(),
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                revision: 0,
                label_selector: String::new(),
                field_selector: String::new(),
            });

            println!("Listing snapshots from StateSvc at {} ...", state_svc_addr);
            let response = client.list(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else {
                let mut found = 0;
                for obj in &resp.objs {
                    let data: serde_json::Value = serde_json::from_str(&obj.data).unwrap_or(serde_json::json!({"raw": obj.data}));
                    let create_type = data.get("spec")
                        .and_then(|s| s.get("create_type"))
                        .and_then(|c| c.as_str())
                        .unwrap_or("?");
                    if create_type != "Snapshot" {
                        continue;
                    }
                    // Snapshots are checkpoint registrations, not pods: they have
                    // no lifecycle state and no pod resources (gpu/port); listing
                    // one means it is built and restorable from disk.
                    println!("  {}", obj.name);
                    found += 1;
                }
                if found == 0 {
                    println!("  (no snapshot pods)");
                }
            }
        }
        "get_snapshot" => {
            let tenant = args.get(3).map(|s| s.as_str()).unwrap_or("public");
            let namespace = args.get(4).map(|s| s.as_str()).unwrap_or("default");
            let name = args.get(5).map(|s| s.as_str()).unwrap_or("");

            if name.is_empty() {
                eprintln!("get_snapshot requires a pod name");
                std::process::exit(1);
            }

            let host = extract_host(na_addr);
            let state_svc_addr = format!("http://{}:{}", host, STATE_SVC_PORT);

            let mut client = ixmeta::ix_meta_service_client::IxMetaServiceClient::connect(state_svc_addr.clone())
                .await?;

            let request = tonic::Request::new(ixmeta::GetRequestMessage {
                obj_type: "pod".to_string(),
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                name: name.to_string(),
                revision: 0,
            });

            println!("Getting snapshot {}/{}/{} from StateSvc at {} ...", tenant, namespace, name, state_svc_addr);
            let response = client.get(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else if let Some(obj) = resp.obj {
                let data: serde_json::Value = serde_json::from_str(&obj.data).unwrap_or(serde_json::json!({"raw": obj.data}));
                let create_type = data.get("spec")
                    .and_then(|s| s.get("create_type"))
                    .and_then(|c| c.as_str())
                    .unwrap_or("?");
                if create_type != "Snapshot" {
                    println!("Not a snapshot pod (create_type={})", create_type);
                } else {
                    println!("{}", serde_json::to_string_pretty(&data).unwrap_or(obj.data));
                }
            } else {
                println!("Pod not found");
            }
        }
        "read_pod_log" => {
            let tenant = args.get(3).map(|s| s.as_str()).unwrap_or("public");
            let namespace = args.get(4).map(|s| s.as_str()).unwrap_or("default");
            let funcname = args.get(5).map(|s| s.as_str()).unwrap_or("");
            let fprevision: i64 = args.get(6).and_then(|s| s.parse().ok()).unwrap_or(1);
            let id = args.get(7).map(|s| s.as_str()).unwrap_or("1");

            if funcname.is_empty() {
                eprintln!("read_pod_log requires a funcname");
                std::process::exit(1);
            }

            let mut client =
                na::node_agent_service_client::NodeAgentServiceClient::connect(na_addr.to_string())
                    .await?;

            let request = tonic::Request::new(na::ReadPodLogReq {
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                funcname: funcname.to_string(),
                fprevision,
                id: id.to_string(),
            });

            println!("Reading pod log for {}/{}/{}/{}/{} ...", tenant, namespace, funcname, fprevision, id);
            let response = client.read_pod_log(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else {
                println!("{}", resp.log);
            }
        }
        "remove_snapshot" => {
            let funckey = args.get(3).map(|s| s.as_str()).unwrap_or("");

            if funckey.is_empty() {
                eprintln!("remove_snapshot requires a funckey");
                std::process::exit(1);
            }

            let mut client =
                na::node_agent_service_client::NodeAgentServiceClient::connect(na_addr.to_string())
                    .await?;

            let request = tonic::Request::new(na::RemoveSnapshotReq {
                funckey: funckey.to_string(),
            });

            println!("Removing snapshot/funckey={} ...", funckey);
            let response = client.remove_snapshot(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else {
                println!("Success");
            }
        }
        "resume_pod" => {
            let podkey = args.get(3).map(|s| s.as_str()).unwrap_or("");
            let alloc_resources = args.get(4).map(|s| s.as_str()).unwrap_or("");
            let terminate_pods_arg = args.get(5).map(|s| s.as_str()).unwrap_or("");

            let (tenant, namespace, funcname, fprevision, id) =
                parse_podkey(podkey).unwrap_or_else(|e| {
                    eprintln!("resume_pod: {}", e);
                    std::process::exit(1);
                });
            if alloc_resources.is_empty() {
                eprintln!("resume_pod requires an alloc_resources JSON string");
                std::process::exit(1);
            }

            // terminate_pods: comma-separated pod refs, each "<funcname>/<id>" (uses
            // the resume pod's tenant/namespace/fprevision) or a full
            // "<tenant>/<namespace>/<funcname>/<fprevision>/<id>".
            let terminate_pods: Vec<na::TerminatePodReq> = if terminate_pods_arg.is_empty() {
                Vec::new()
            } else {
                terminate_pods_arg
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .map(|ref_str| {
                        let parts: Vec<&str> = ref_str.trim().split('/').collect();
                        if parts.len() >= 5 {
                            na::TerminatePodReq {
                                tenant: parts[0].to_string(),
                                namespace: parts[1].to_string(),
                                funcname: parts[2].to_string(),
                                fprevision: parts[3].parse().unwrap_or(fprevision),
                                id: parts[4].to_string(),
                            }
                        } else if parts.len() >= 2 {
                            na::TerminatePodReq {
                                tenant: tenant.to_string(),
                                namespace: namespace.to_string(),
                                funcname: parts[0].to_string(),
                                fprevision,
                                id: parts[1].to_string(),
                            }
                        } else {
                            na::TerminatePodReq {
                                tenant: tenant.to_string(),
                                namespace: namespace.to_string(),
                                funcname: funcname.to_string(),
                                fprevision,
                                id: parts[0].to_string(),
                            }
                        }
                    })
                    .collect()
            };

            let mut client =
                na::node_agent_service_client::NodeAgentServiceClient::connect(na_addr.to_string())
                    .await?;

            let request = tonic::Request::new(na::ResumePodReq {
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                funcname: funcname.to_string(),
                fprevision,
                id: id.to_string(),
                alloc_resources: alloc_resources.to_string(),
                terminate_pods,
            });

            println!("Resuming pod {} ...", podkey.trim());
            let response = client.resume_pod(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else {
                println!("Success");
            }
        }
        "terminate_pod" => {
            let tenant = args.get(3).map(|s| s.as_str()).unwrap_or("public");
            let namespace = args.get(4).map(|s| s.as_str()).unwrap_or("default");
            let funcname = args.get(5).map(|s| s.as_str()).unwrap_or("");
            let fprevision: i64 = args.get(6).and_then(|s| s.parse().ok()).unwrap_or(1);
            let id = args.get(7).map(|s| s.as_str()).unwrap_or("1");

            if funcname.is_empty() {
                eprintln!("terminate_pod requires a funcname");
                std::process::exit(1);
            }

            let mut client =
                na::node_agent_service_client::NodeAgentServiceClient::connect(na_addr.to_string())
                    .await?;

            let request = tonic::Request::new(na::TerminatePodReq {
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                funcname: funcname.to_string(),
                fprevision,
                id: id.to_string(),
            });

            println!("Terminating pod {}/{}/{}/{}/{} ...", tenant, namespace, funcname, fprevision, id);
            let response = client.terminate_pod(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else {
                println!("Success");
            }
        }
        "swapout_pod" => {
            let podkey = args.get(3).map(|s| s.as_str()).unwrap_or("");
            let (tenant, namespace, funcname, fprevision, id) =
                parse_podkey(podkey).unwrap_or_else(|e| {
                    eprintln!("swapout_pod: {}", e);
                    std::process::exit(1);
                });

            let mut client =
                na::node_agent_service_client::NodeAgentServiceClient::connect(na_addr.to_string())
                    .await?;

            let request = tonic::Request::new(na::CrSwapoutReq {
                tenant: tenant.to_string(),
                namespace: namespace.to_string(),
                funcname: funcname.to_string(),
                fprevision,
                id: id.to_string(),
            });

            println!("Swapping out pod {} ...", podkey.trim());
            let response = client.swapout_pod(request).await?;
            let resp = response.into_inner();

            if !resp.error.is_empty() {
                println!("Error: {}", resp.error);
            } else {
                println!("Success");
            }
        }
        "watch" => {
            let obj_type = args.get(3).map(|s| s.as_str()).unwrap_or("pod");
            let tenant = args.get(4).map(|s| s.as_str()).unwrap_or("public");
            let namespace = args.get(5).map(|s| s.as_str()).unwrap_or("default");
            let duration_secs: u64 = args.get(6).and_then(|s| s.parse().ok()).unwrap_or(0);

            // snapshots live in the "pod" store (create_type=="Snapshot", id=="0");
            // map obj_type="snapshot" to the "pod" store and filter below.
            let is_snapshot = obj_type == "snapshot";
            let store_type = if is_snapshot { "pod" } else { obj_type };

            let host = extract_host(na_addr);
            let state_svc_addr = format!("http://{}:{}", host, STATE_SVC_PORT);

            let deadline = if duration_secs > 0 {
                Some(std::time::Instant::now() + std::time::Duration::from_secs(duration_secs))
            } else {
                None
            };

            println!(
                "Watching {}/{} obj_type={} from StateSvc at {} (Ctrl-C to stop) ...",
                tenant, namespace, obj_type, state_svc_addr
            );

            // Reconnect loop: survive StateSvc (na) restarts and transient stream drops.
            'reconnect: loop {
                if let Some(dl) = deadline {
                    if std::time::Instant::now() >= dl {
                        println!("Watch timeout ({}s) reached", duration_secs);
                        break;
                    }
                }

                let mut client = match ixmeta::ix_meta_service_client::IxMetaServiceClient::connect(state_svc_addr.clone()).await {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("[watch] connect failed: {}; retrying in 2s ...", e);
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        continue;
                    }
                };

                let request = tonic::Request::new(ixmeta::WatchRequestMessage {
                    obj_type: store_type.to_string(),
                    tenant: tenant.to_string(),
                    namespace: namespace.to_string(),
                    revision: 0,
                    label_selector: String::new(),
                    field_selector: String::new(),
                });

                let mut stream = match client.watch(request).await {
                    Ok(s) => s.into_inner(),
                    Err(e) => {
                        eprintln!("[watch] watch failed: {}; retrying in 2s ...", e);
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        continue;
                    }
                };

                loop {
                    if let Some(dl) = deadline {
                        if std::time::Instant::now() >= dl {
                            println!("Watch timeout ({}s) reached", duration_secs);
                            break 'reconnect;
                        }
                    }
                    match tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        stream.message(),
                    )
                    .await
                    {
                        Ok(Ok(Some(ev))) => {
                            let et = match ev.event_type {
                                1 => "ADDED",
                                2 => "MODIFIED",
                                3 => "DELETED",
                                4 => "INIT_DONE",
                                n => {
                                    println!("  event_type={} (unknown)", n);
                                    continue;
                                }
                            };
                            if let Some(obj) = ev.obj {
                                let data: serde_json::Value =
                                    serde_json::from_str(&obj.data).unwrap_or(serde_json::json!({"raw": obj.data}));
                                if is_snapshot {
                                    let create_type = data.get("spec")
                                        .and_then(|s| s.get("create_type"))
                                        .and_then(|c| c.as_str())
                                        .unwrap_or("");
                                    if create_type != "Snapshot" {
                                        continue;
                                    }
                                }
                                let state = data.get("status")
                                    .and_then(|s| s.get("state"))
                                    .and_then(|s| s.as_str())
                                    .unwrap_or("?");
                                let funcname = data.get("spec")
                                    .and_then(|s| s.get("funcname"))
                                    .and_then(|f| f.as_str())
                                    .unwrap_or("?");
                                let id = data.get("spec")
                                    .and_then(|s| s.get("id"))
                                    .and_then(|i| i.as_str())
                                    .unwrap_or("?");
                                println!(
                                    "{} {}/{}/{}  name={}  state={}  funcname={}  id={}  rev={}",
                                    et, obj.tenant, obj.namespace, obj.kind, obj.name, state, funcname, id, obj.revision
                                );
                            } else {
                                println!("{} (no obj)", et);
                            }
                        }
                        Ok(Ok(None)) => {
                            println!("[watch] stream closed; reconnecting ...");
                            break;
                        }
                        Ok(Err(e)) => {
                            eprintln!("[watch] stream error: {}; reconnecting ...", e);
                            break;
                        }
                        Err(_elapsed) => {
                            // 5s idle timeout: keep waiting (stream stays open).
                            continue;
                        }
                    }
                }
            }
        }
        _ => {
            eprintln!("Unknown command: {}", command);
            usage();
            std::process::exit(1);
        }
    }

    Ok(())
}
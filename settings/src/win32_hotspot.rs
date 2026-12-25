//! Native Windows hotspot boundary. No PowerShell and no physical-adapter fallback.
use crate::control::hotspot::{
    Environment, HOTSPOT_TUN_DNS_PEER, HOTSPOT_TUN_IP, HotspotDiagnostics, HotspotSystem,
    Observation, Plan, Sidecar, error,
};
use crate::{Result, win32};
use std::{
    mem::MaybeUninit,
    net::Ipv4Addr,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Networking::{
        Connectivity::NetworkInformation,
        NetworkOperators::{
            NetworkOperatorTetheringManager, TetheringOperationStatus, TetheringOperationalState,
            TetheringWiFiBand,
        },
    },
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND,
            ERROR_OBJECT_ALREADY_EXISTS, VARIANT_TRUE,
        },
        NetworkManagement::{
            IpHelper::*,
            Ndis::{
                IF_OPER_STATUS, IfOperStatusDown, IfOperStatusNotPresent, IfOperStatusUp,
                MediaConnectStateConnected, MediaConnectStateUnknown, NET_LUID_LH,
            },
            NetManagement::*,
            WindowsFirewall::*,
        },
        Networking::WinSock::{AF_INET, MIB_IPPROTO_NETMGMT, SOCKADDR_IN, SOCKADDR_INET},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage},
            Registry::*,
            Services::*,
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
    },
    core::{BSTR, GUID, HSTRING, Interface, PCWSTR, PWSTR, w},
};
pub(crate) struct NativeHotspot;
static PROCESS_MTA_COOKIE: Mutex<Option<usize>> = Mutex::new(None);

fn keep_process_mta_alive() -> Result<()> {
    let mut cookie = PROCESS_MTA_COOKIE
        .lock()
        .map_err(|_| error("HOTSPOT_WINRT", "无法保持 Windows 热点接口可用。"))?;
    if cookie.is_none() {
        // SAFETY: the process retains this cookie and intentionally never decrements it, keeping the MTA alive for cached WinRT factories.
        let value = unsafe { CoIncrementMTAUsage() }
            .map_err(|_| error("HOTSPOT_WINRT", "无法保持 Windows 热点接口可用。"))?;
        *cookie = Some(value.0 as usize);
    }
    Ok(())
}

fn ipv4_interface_row(luid: NET_LUID_LH) -> MaybeUninit<MIB_IPINTERFACE_ROW> {
    let mut row = MaybeUninit::<MIB_IPINTERFACE_ROW>::uninit();
    let pointer = row.as_mut_ptr();
    // SAFETY: InitializeIpInterfaceEntry initializes the raw SDK row; field writes avoid references to its BOOLEAN sentinels.
    unsafe {
        InitializeIpInterfaceEntry(pointer);
        std::ptr::addr_of_mut!((*pointer).Family).write(AF_INET);
        std::ptr::addr_of_mut!((*pointer).InterfaceLuid).write(luid);
        std::ptr::addr_of_mut!((*pointer).UseAutomaticMetric).write(false);
        std::ptr::addr_of_mut!((*pointer).Metric).write(5000);
        std::ptr::addr_of_mut!((*pointer).SitePrefixLength).write(0);
    }
    row
}

fn ipv4_default_route_row(luid: NET_LUID_LH) -> MaybeUninit<MIB_IPFORWARD_ROW2> {
    let mut route = MaybeUninit::<MIB_IPFORWARD_ROW2>::uninit();
    let pointer = route.as_mut_ptr();
    // SAFETY: InitializeIpForwardEntry initializes the raw SDK row; field writes avoid references to its BOOLEAN sentinels.
    unsafe {
        InitializeIpForwardEntry(pointer);
        std::ptr::addr_of_mut!((*pointer).InterfaceLuid).write(luid);
        std::ptr::addr_of_mut!((*pointer).DestinationPrefix).write(IP_ADDRESS_PREFIX {
            Prefix: SOCKADDR_INET {
                Ipv4: SOCKADDR_IN {
                    sin_family: AF_INET,
                    ..Default::default()
                },
            },
            PrefixLength: 0,
        });
        std::ptr::addr_of_mut!((*pointer).NextHop).write(SOCKADDR_INET {
            Ipv4: SOCKADDR_IN {
                sin_family: AF_INET,
                ..Default::default()
            },
        });
        std::ptr::addr_of_mut!((*pointer).Metric).write(5000);
        std::ptr::addr_of_mut!((*pointer).Protocol).write(MIB_IPPROTO_NETMGMT);
    }
    route
}

struct Apartment(bool);
impl Apartment {
    fn new() -> Result<Self> {
        keep_process_mta_alive()?;
        // SAFETY: initialize only this thread; RPC_E_CHANGED_MODE means its caller already owns an apartment.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self(true)),
            Err(e) if e.code().0 == 0x80010106_u32 as i32 => Ok(Self(false)),
            Err(_) => Err(error("HOTSPOT_WINRT", "无法初始化 Windows 热点接口。")),
        }
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: paired with successful RoInitialize on this thread; the process-level MTA usage remains held.
            unsafe { RoUninitialize() };
        }
    }
}
fn native<T>(result: windows::core::Result<T>) -> Result<T> {
    result.map_err(|_| {
        error(
            "HOTSPOT_SYSTEM",
            "Windows 热点操作失败；未返回可能含敏感值的系统消息。",
        )
    })
}
fn manager(guid: &str) -> Result<NetworkOperatorTetheringManager> {
    let expected =
        GUID::try_from(guid).map_err(|_| error("HOTSPOT_IDENTITY", "热点网卡 GUID 无效。"))?;
    for profile in native(NetworkInformation::GetConnectionProfiles())? {
        if native(profile.NetworkAdapter())
            .and_then(|a| native(a.NetworkAdapterId()))
            .ok()
            == Some(expected)
        {
            return native(NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile));
        }
    }
    Err(error(
        "HOTSPOT_SOURCE_MISSING",
        "没有与指定 TUN GUID 精确匹配的连接配置，未回退到其他网卡。",
    ))
}
macro_rules! await_winrt {
    ($operation:expr, $timeout:expr) => {{
        let op = native($operation)?;
        let deadline = Instant::now() + $timeout;
        // The WinRT ABI value of AsyncStatus::Started is 0.
        while native(op.Status())?.0 == 0 {
            if Instant::now() >= deadline {
                let _ = op.Cancel();
                return Err(error("HOTSPOT_TRANSITION_BUSY", "Windows 热点操作超时。"));
            }
            thread::sleep(Duration::from_millis(30));
        }
        native(op.GetResults())
    }};
}
struct UnicastTable(*mut MIB_UNICASTIPADDRESS_TABLE);
impl Drop for UnicastTable {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer was allocated by GetUnicastIpAddressTable and is freed exactly once.
            unsafe { FreeMibTable(self.0.cast()) };
        }
    }
}

#[derive(Clone, Debug)]
struct GatewayRow {
    ip: Ipv4Addr,
    prefix_length: u8,
    if_type: u32,
    oper_status: IF_OPER_STATUS,
    alias: String,
    description: String,
    is_meta_tun: bool,
    transmit_link_speed: u64,
    receive_link_speed: u64,
}

fn link_speed_mbps_from_bps(tx_bps: u64, rx_bps: u64) -> Option<u64> {
    let valid = |v: u64| v > 0 && v != u64::MAX;
    let best = match (valid(tx_bps), valid(rx_bps)) {
        (true, true) => Some(tx_bps.max(rx_bps)),
        (true, false) => Some(tx_bps),
        (false, true) => Some(rx_bps),
        (false, false) => None,
    }?;
    Some((best / 1_000_000).max(1))
}

fn evaluate_gateway_and_link_speed(
    rows: &[GatewayRow],
    tun_device: &str,
) -> (bool, String, Option<u64>) {
    let mut apipa_detected = false;
    let mut apipa_speed = None;
    for row in rows {
        if row.oper_status != IfOperStatusUp {
            continue;
        }
        if row.if_type == IF_TYPE_SOFTWARE_LOOPBACK || row.ip.is_loopback() {
            continue;
        }
        if row.is_meta_tun || row.alias.eq_ignore_ascii_case(tun_device) {
            continue;
        }
        if row.ip == Ipv4Addr::new(192, 168, 137, 1) && row.prefix_length == 24 {
            let speed = link_speed_mbps_from_bps(row.transmit_link_speed, row.receive_link_speed);
            return (true, "192.168.137.1".into(), speed);
        }
        let octets = row.ip.octets();
        if octets[0] == 169
            && octets[1] == 254
            && is_wifi_or_virtual_ap(row.if_type, &row.description)
        {
            apipa_detected = true;
            if apipa_speed.is_none() {
                apipa_speed =
                    link_speed_mbps_from_bps(row.transmit_link_speed, row.receive_link_speed);
            }
        }
    }
    if apipa_detected {
        (false, "169.254.x.x".into(), apipa_speed)
    } else {
        (false, String::new(), None)
    }
}

fn is_wifi_or_virtual_ap(if_type: u32, description: &str) -> bool {
    if if_type == IF_TYPE_IEEE80211 {
        return true;
    }
    let lower = description.to_ascii_lowercase();
    lower.contains("wi-fi direct")
        || lower.contains("hosted network")
        || lower.contains("microsoft wi-fi")
}

#[cfg(test)]
fn evaluate_gateway_rows(rows: &[GatewayRow], tun_device: &str) -> (bool, String) {
    let (ready, ip, _) = evaluate_gateway_and_link_speed(rows, tun_device);
    (ready, ip)
}

fn query_gateway_and_link_speed(tun_device: &str) -> Result<(bool, String, Option<u64>)> {
    let mut raw_table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    // SAFETY: AF_INET requests the IPv4 unicast table; on success ownership transfers to UnicastTable.
    unsafe { GetUnicastIpAddressTable(AF_INET, &mut raw_table) }
        .ok()
        .map_err(|_| error("HOTSPOT_NETWORK", "无法查询本机 IPv4 网关地址表。"))?;
    let table = UnicastTable(raw_table);
    if table.0.is_null() {
        return Ok((false, String::new(), None));
    }
    // SAFETY: table.0 is a valid non-null MIB_UNICASTIPADDRESS_TABLE allocated by GetUnicastIpAddressTable
    // containing NumEntries contiguous MIB_UNICASTIPADDRESS_ROW entries starting at Table.
    let entries = unsafe {
        let count = (*table.0).NumEntries as usize;
        let first = std::ptr::addr_of!((*table.0).Table).cast::<MIB_UNICASTIPADDRESS_ROW>();
        std::slice::from_raw_parts(first, count)
    };
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        // SAFETY: si_family is the common header field of SOCKADDR_INET; when AF_INET, Ipv4.sin_addr is initialized.
        let ip = unsafe {
            if entry.Address.si_family != AF_INET {
                continue;
            }
            Ipv4Addr::from(entry.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes())
        };
        let mut if_row = MIB_IF_ROW2 {
            InterfaceLuid: entry.InterfaceLuid,
            ..Default::default()
        };
        // SAFETY: if_row is initialized with the exact InterfaceLuid from the unicast entry.
        if unsafe { GetIfEntry2(&mut if_row) }.ok().is_err() {
            continue;
        }
        rows.push(GatewayRow {
            ip,
            prefix_length: entry.OnLinkPrefixLength,
            if_type: if_row.Type,
            oper_status: if_row.OperStatus,
            alias: interface_text(&if_row.Alias),
            description: interface_text(&if_row.Description),
            is_meta_tun: is_meta_tunnel(&if_row, tun_device),
            transmit_link_speed: if_row.TransmitLinkSpeed,
            receive_link_speed: if_row.ReceiveLinkSpeed,
        });
    }
    Ok(evaluate_gateway_and_link_speed(&rows, tun_device))
}

fn query_gateway_status(tun_device: &str) -> Result<(bool, String)> {
    let (ready, ip, _) = query_gateway_and_link_speed(tun_device)?;
    Ok((ready, ip))
}

fn adapter_row(name: &str) -> Result<Option<MIB_IF_ROW2>> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut row = MIB_IF_ROW2::default();
    // SAFETY: wide is NUL-terminated and the output LUID belongs to an initialized writable row.
    let result =
        unsafe { ConvertInterfaceAliasToLuid(PCWSTR(wide.as_ptr()), &mut row.InterfaceLuid) };
    if matches!(
        result,
        ERROR_INVALID_PARAMETER | ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND
    ) {
        return Ok(None);
    }
    result
        .ok()
        .map_err(|_| error("HOTSPOT_NETWORK", "无法核对指定 TUN 别名。"))?;
    // SAFETY: row is initialized and InterfaceLuid identifies the exact alias just resolved.
    let result = unsafe { GetIfEntry2(&mut row) };
    if matches!(result, ERROR_FILE_NOT_FOUND | ERROR_NOT_FOUND) {
        return Ok(None);
    }
    result
        .ok()
        .map_err(|_| error("HOTSPOT_NETWORK", "无法核对指定 TUN 网卡状态。"))?;
    Ok(Some(row))
}

fn interface_text(value: &[u16]) -> String {
    let end = value
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

fn is_meta_tunnel_description(desc: &str) -> bool {
    if desc == "Meta Tunnel" {
        return true;
    }
    desc.strip_prefix("Meta Tunnel #")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

fn is_meta_tunnel(row: &MIB_IF_ROW2, name: &str) -> bool {
    row.Type == IF_TYPE_PROP_VIRTUAL
        && interface_text(&row.Alias).eq_ignore_ascii_case(name)
        && is_meta_tunnel_description(&interface_text(&row.Description))
        // HardwareInterface, FilterInterface and ConnectorPresent must all be clear.
        && row.InterfaceAndOperStatusFlags._bitfield & 0b0000_0111 == 0
}

fn is_offline_placeholder(row: &MIB_IF_ROW2, name: &str) -> bool {
    is_meta_tunnel(row, name)
        && (row.OperStatus == IfOperStatusDown || row.OperStatus == IfOperStatusNotPresent)
        && row.MediaConnectState == MediaConnectStateUnknown
        && row.InterfaceAndOperStatusFlags._bitfield == 0
}

fn ensure_adapter_available(row: Option<&MIB_IF_ROW2>, name: &str) -> Result<()> {
    if row.is_some_and(|row| !is_offline_placeholder(row, name)) {
        return Err(error(
            "HOTSPOT_ADAPTER_IN_USE",
            "指定 TUN 别名正被占用，且不符合离线 Meta Tunnel 占位特征；拒绝接管。",
        ));
    }
    Ok(())
}

fn wait_for_adapter(
    name: &str,
    timeout: Duration,
    mut owns: impl FnMut() -> bool,
    mut query: impl FnMut() -> Result<Option<MIB_IF_ROW2>>,
) -> Result<NET_LUID_LH> {
    let deadline = Instant::now() + timeout;
    loop {
        if !owns() {
            return Err(error("HOTSPOT_CORE_EXITED", "热点边车在网卡就绪前退出。"));
        }
        let row = query()?;
        if !owns() {
            return Err(error("HOTSPOT_CORE_EXITED", "热点边车在网卡就绪前退出。"));
        }
        if let Some(row) = row {
            if !is_meta_tunnel(&row, name) {
                return Err(error(
                    "HOTSPOT_ADAPTER_IN_USE",
                    "指定 TUN 别名不再属于预期虚拟接口；未配置其他网卡。",
                ));
            }
            // NotAuthenticated, NotMediaConnected, Paused and LowPower also prevent readiness.
            if row.OperStatus == IfOperStatusUp
                && row.MediaConnectState == MediaConnectStateConnected
                && row.InterfaceAndOperStatusFlags._bitfield & 0b0111_1111 == 0
            {
                return Ok(row.InterfaceLuid);
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(error(
                "HOTSPOT_SOURCE_MISSING",
                "指定 TUN 网卡尚未就绪；未采用离线占位或其他网卡。",
            ));
        }
        thread::sleep(Duration::from_millis(100).min(remaining));
    }
}
struct RegistryKey(HKEY);
impl RegistryKey {
    fn open(write: bool) -> Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: fixed HKLM subkey; output handle is owned by RegistryKey.
        unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                w!("SYSTEM\\CurrentControlSet\\Services\\icssvc\\Settings"),
                Some(0),
                if write {
                    KEY_QUERY_VALUE | KEY_SET_VALUE
                } else {
                    KEY_QUERY_VALUE
                },
                &mut key,
            )
        }
        .ok()
        .map_err(|_| error("HOTSPOT_REGISTRY", "无法访问移动热点超时设置。"))?;
        Ok(Self(key))
    }
    fn get(&self, name: PCWSTR) -> Result<Option<u32>> {
        let mut value = 0u32;
        let mut kind = REG_VALUE_TYPE::default();
        let mut len = 4;
        // SAFETY: output points to a four-byte u32, matching len; handle stays alive.
        let result = unsafe {
            RegQueryValueExW(
                self.0,
                name,
                None,
                Some(&mut kind),
                Some((&mut value as *mut u32).cast()),
                Some(&mut len),
            )
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        result
            .ok()
            .map_err(|_| error("HOTSPOT_REGISTRY", "无法读取热点超时设置。"))?;
        if kind != REG_DWORD || len != 4 {
            return Err(error("HOTSPOT_REGISTRY", "热点超时设置类型不符合预期。"));
        }
        Ok(Some(value))
    }
    fn set(&self, name: PCWSTR, value: u32) -> Result<()> {
        // SAFETY: the key is live, the name is a static wide string and the DWORD lives through the call.
        unsafe { RegSetValueExW(self.0, name, Some(0), REG_DWORD, Some(&value.to_le_bytes())) }
            .ok()
            .map_err(|_| error("HOTSPOT_REGISTRY", "无法保存热点超时设置。"))
    }
}
impl Drop for RegistryKey {
    fn drop(&mut self) {
        // SAFETY: exclusively owned registry handle.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

const ICSSVC_TIMEOUTS: [(PCWSTR, u32); 3] = [
    (w!("PeerlessTimeoutEnabled"), 0),
    (w!("PeerlessTimeout"), 120),
    (w!("PublicConnectionTimeout"), 60),
];

fn timeout_changes(
    mut read: impl FnMut(PCWSTR) -> Result<Option<u32>>,
) -> Result<Vec<(PCWSTR, u32)>> {
    let mut changes = Vec::new();
    for (name, target) in ICSSVC_TIMEOUTS {
        if read(name)? != Some(target) {
            changes.push((name, target));
        }
    }
    Ok(changes)
}

struct ServiceHandle(SC_HANDLE);

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        // SAFETY: each successful SCM open transfers one handle to exactly one wrapper.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

impl ServiceHandle {
    fn open_icssvc_with_access(access: u32) -> Result<Self> {
        // SAFETY: null machine and database select the local active service database.
        let manager = unsafe { OpenSCManagerW(None, None, SC_MANAGER_CONNECT) }
            .map(Self)
            .map_err(|_| error("HOTSPOT_SCM_OPEN", "无法连接 Windows 服务管理器。"))?;
        // SAFETY: manager is live and the service name is a static NUL-terminated string.
        unsafe { OpenServiceW(manager.0, w!("icssvc"), access) }
            .map(Self)
            .map_err(|_| error("HOTSPOT_SERVICE_OPEN", "无法打开移动热点服务。"))
    }

    fn open_icssvc() -> Result<Self> {
        Self::open_icssvc_with_access(SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_START)
    }

    fn open_icssvc_readonly() -> Result<Self> {
        Self::open_icssvc_with_access(SERVICE_QUERY_STATUS)
    }

    fn state(&self) -> Result<SERVICE_STATUS_CURRENT_STATE> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        // SAFETY: the initialized repr(C) status contains only nine 32-bit integer fields,
        // with no padding. The exclusive slice spans exactly that aligned output buffer.
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(
                std::ptr::addr_of_mut!(status).cast::<u8>(),
                size_of::<SERVICE_STATUS_PROCESS>(),
            )
        };
        // SAFETY: the service handle is live and both outputs remain writable for the call.
        unsafe { QueryServiceStatusEx(self.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed) }
            .map_err(|_| error("HOTSPOT_SERVICE_QUERY", "无法查询移动热点服务状态。"))?;
        Ok(status.dwCurrentState)
    }

    fn stop(&self) -> Result<()> {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: only the opened icssvc service receives STOP and status is a writable output.
        unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut status) }
            .map_err(|_| error("HOTSPOT_SERVICE_STOP", "无法停止移动热点服务。"))
    }

    fn start(&self) -> Result<()> {
        // SAFETY: the service handle has START access and no argument array is supplied.
        unsafe { StartServiceW(self.0, None) }
            .map_err(|_| error("HOTSPOT_SERVICE_START", "无法启动移动热点服务。"))
    }
}

fn icssvc_stop_pending_message() -> &'static str {
    "检测到 Windows 移动热点服务 (icssvc) 卡在停止挂起 (SERVICE_STOP_PENDING) 状态，无法启动或重置热点；该服务与系统网络服务共享 svchost 进程，严禁强杀 svchost.exe，请稍候等待系统释放或在必要时重启电脑后重试。"
}

fn restart_service(
    start_if_stopped: bool,
    mut query: impl FnMut() -> Result<SERVICE_STATUS_CURRENT_STATE>,
    stop: impl FnOnce() -> Result<()>,
    start: impl FnOnce() -> Result<()>,
    mut wait_for_poll: impl FnMut() -> bool,
) -> Result<()> {
    let mut state = query()?;
    let mut poll = |current_state: SERVICE_STATUS_CURRENT_STATE| {
        if !wait_for_poll() {
            let message = if current_state == SERVICE_STOP_PENDING {
                icssvc_stop_pending_message()
            } else {
                "等待移动热点服务切换状态超时。"
            };
            return Err(error("HOTSPOT_SERVICE_TIMEOUT", message));
        }
        query()
    };
    if state == SERVICE_STOPPED {
        if !start_if_stopped {
            return Ok(());
        }
    } else {
        while state == SERVICE_START_PENDING {
            state = poll(state)?;
        }
        match state {
            SERVICE_RUNNING => stop()?,
            SERVICE_STOP_PENDING | SERVICE_STOPPED => {}
            _ => {
                return Err(error(
                    "HOTSPOT_SERVICE_STATE",
                    "移动热点服务状态异常，无法安全重启。",
                ));
            }
        }
        while state != SERVICE_STOPPED {
            state = poll(state)?;
        }
    }
    start()?;
    loop {
        match poll(state)? {
            SERVICE_RUNNING => return Ok(()),
            SERVICE_START_PENDING => state = SERVICE_START_PENDING,
            _ => {
                return Err(error(
                    "HOTSPOT_SERVICE_START",
                    "移动热点服务未能进入运行状态。",
                ));
            }
        }
    }
}

fn restart_active_service(
    query: impl FnMut() -> Result<SERVICE_STATUS_CURRENT_STATE>,
    stop: impl FnOnce() -> Result<()>,
    start: impl FnOnce() -> Result<()>,
    wait_for_poll: impl FnMut() -> bool,
) -> Result<()> {
    restart_service(false, query, stop, start, wait_for_poll)
}

fn force_restart_service(
    query: impl FnMut() -> Result<SERVICE_STATUS_CURRENT_STATE>,
    stop: impl FnOnce() -> Result<()>,
    start: impl FnOnce() -> Result<()>,
    wait_for_poll: impl FnMut() -> bool,
) -> Result<()> {
    restart_service(true, query, stop, start, wait_for_poll)
}

struct NetConfig {
    config: INetCfg,
    lock: INetCfgLock,
    initialized: bool,
}
impl NetConfig {
    fn open() -> Result<Self> {
        // SAFETY: initialized apartment and SDK CLSID; returned COM pointers own references.
        let config: INetCfg = native(unsafe {
            CoCreateInstance(
                &GUID::from_u128(0x5b035261_40f9_11d1_aaec_00805fc1270e),
                None,
                CLSCTX_INPROC_SERVER,
            )
        })?;
        let lock: INetCfgLock = native(config.cast())?;
        // SAFETY: no optional output string requested. Check S_OK, not S_FALSE (lock denied).
        let hr = unsafe {
            (Interface::vtable(&lock).AcquireWriteLock)(
                Interface::as_raw(&lock),
                2000,
                w!("Antigravity Hotspot"),
                std::ptr::null_mut(),
            )
        };
        if hr.0 != 0 {
            return Err(error("HOTSPOT_NETWORK_BUSY", "Windows 网络配置写锁正忙。"));
        }
        let mut owned = Self {
            config,
            lock,
            initialized: false,
        };
        // SAFETY: write lock held and reserved pointer absent.
        native(unsafe { owned.config.Initialize(None) })?;
        owned.initialized = true;
        Ok(owned)
    }
}
impl Drop for NetConfig {
    fn drop(&mut self) {
        // SAFETY: own initialized COM object and write lock on this thread.
        unsafe {
            if self.initialized {
                let _ = self.config.Uninitialize();
            }
            let _ = self.lock.ReleaseWriteLock();
        }
    }
}
fn disable_tun_ipv6(guid: GUID) -> Result<()> {
    let guard = NetConfig::open()?;
    // SAFETY: all COM interfaces and output pointers are scoped; enumerate only NET class, compare exact GUID before unbinding.
    unsafe {
        let mut protocol = None;
        native(
            guard
                .config
                .FindComponent(w!("ms_tcpip6"), Some(&mut protocol)),
        )?;
        let protocol =
            protocol.ok_or_else(|| error("HOTSPOT_NETWORK", "未找到 IPv6 绑定组件。"))?;
        let binding: INetCfgComponentBindings = native(protocol.cast())?;
        let mut enumeration = None;
        native(guard.config.EnumComponents(
            &GUID::from_u128(0x4d36e972_e325_11ce_bfc1_08002be10318),
            Some(&mut enumeration),
        ))?;
        let enumeration =
            enumeration.ok_or_else(|| error("HOTSPOT_NETWORK", "无法枚举 TUN 绑定。"))?;
        loop {
            let mut row = [None];
            let mut count = 0;
            native(enumeration.Next(&mut row, Some(&mut count)))?;
            if count == 0 {
                break;
            }
            if let Some(adapter) = row[0].take() {
                let mut actual = GUID::zeroed();
                native(adapter.GetInstanceGuid(Some(&mut actual)))?;
                if actual == guid {
                    native(binding.UnbindFrom(&adapter))?;
                    native(guard.config.Apply())?;
                    return Ok(());
                }
            }
        }
    }
    Err(error(
        "HOTSPOT_SOURCE_MISSING",
        "未找到精确匹配的 TUN 绑定，未修改其他网卡。",
    ))
}
fn configure_adapter(luid: NET_LUID_LH) -> Result<GUID> {
    let mut guid = GUID::zeroed();
    // SAFETY: API pointers reference initialized storage; interface and route operations remain scoped to the exact new TUN LUID.
    unsafe {
        ConvertInterfaceLuidToGuid(&luid, &mut guid)
            .ok()
            .map_err(|_| error("HOTSPOT_NETWORK", "无法核对 TUN GUID。"))?;
        let mut row = ipv4_interface_row(luid);
        SetIpInterfaceEntry(row.as_mut_ptr())
            .ok()
            .map_err(|_| error("HOTSPOT_NETWORK", "无法设置 TUN 跃点。"))?;
        let route = ipv4_default_route_row(luid);
        let result = CreateIpForwardEntry2(route.as_ptr());
        if result != ERROR_OBJECT_ALREADY_EXISTS {
            result
                .ok()
                .map_err(|_| error("HOTSPOT_NETWORK", "无法创建仅限 TUN 的 on-link 默认路由。"))?;
        }
        let mut server: Vec<u16> = HOTSPOT_TUN_DNS_PEER.encode_utf16().chain(Some(0)).collect();
        let dns = DNS_INTERFACE_SETTINGS {
            Version: DNS_INTERFACE_SETTINGS_VERSION1,
            Flags: u64::from(DNS_SETTING_NAMESERVER),
            NameServer: PWSTR(server.as_mut_ptr()),
            ..Default::default()
        };
        SetInterfaceDnsSettings(guid, &dns)
            .ok()
            .map_err(|_| error("HOTSPOT_NETWORK", "无法设置仅限 TUN 的 DNS。"))?;
    }
    disable_tun_ipv6(guid)?;
    Ok(guid)
}
const GROUP: &str = "Antigravity-Hotspot-Guard";

const FIREWALL_RULE_NOT_FOUND_HRESULT: i32 = 0x8007_0002_u32 as i32;
fn missing_firewall_rule(hresult: i32) -> bool {
    hresult == FIREWALL_RULE_NOT_FOUND_HRESULT
}

fn commit_failure(primary: crate::ConfigError, cleanup: Result<()>) -> crate::ConfigError {
    match cleanup {
        Ok(()) => primary,
        Err(cleanup) => error(
            "HOTSPOT_ROLLBACK_FAILED",
            &format!(
                "热点归属记录提交失败（{}），且边车进程回收失败（{}）；请先检查本地恢复状态。",
                primary.code, cleanup.code
            ),
        ),
    }
}
fn complete_cleanup(steps: impl IntoIterator<Item = Result<()>>) -> Result<()> {
    let mut first = None;
    for result in steps {
        if let Err(error) = result
            && first.is_none()
        {
            first = Some(error);
        }
    }
    first.map_or(Ok(()), Err)
}
fn firewall(child: &Sidecar, remove: bool) -> Result<()> {
    let owner = format!(
        "Antigravity owned hotspot {}",
        crate::hash_bytes(child.root.to_string_lossy().to_ascii_lowercase().as_bytes())
    );
    // SAFETY: apartment initialized; COM strings stay live. Only exact names with matching ownership may be removed.
    unsafe {
        let policy: INetFwPolicy2 =
            native(CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER))?;
        let rules = native(policy.Rules())?;
        let steps = [
            ("DNS-UDP", 17, 53, HOTSPOT_TUN_IP),
            ("DNS-TCP", 6, 53, HOTSPOT_TUN_IP),
            (
                "Proxy-TCP",
                6,
                child.options.fallback_mixed_port,
                "192.168.137.1",
            ),
            (
                "Proxy-UDP",
                17,
                child.options.fallback_mixed_port,
                "192.168.137.1",
            ),
        ]
        .into_iter()
        .map(|(suffix, protocol, port, local)| {
            let name = BSTR::from(format!("{GROUP}-{suffix}"));
            match rules.Item(&name) {
                Ok(existing) => {
                    if native(existing.Grouping())? != GROUP
                        || native(existing.Description())? != owner.as_str()
                    {
                        return Err(error(
                            "HOTSPOT_FIREWALL_OWNERSHIP",
                            "同名防火墙规则不属于本项目，未修改。",
                        ));
                    }
                    if remove {
                        return native(rules.Remove(&name));
                    }
                    return Err(error(
                        "HOTSPOT_FIREWALL_EXISTS",
                        "已有项目热点防火墙规则，请先恢复旧会话。",
                    ));
                }
                Err(query_error) if !missing_firewall_rule(query_error.code().0) => {
                    return Err(error(
                        "HOTSPOT_FIREWALL_QUERY",
                        "无法核对热点防火墙规则，未修改规则。",
                    ));
                }
                Err(_) => {}
            }
            if remove || (!child.options.enable_fallback_proxy && suffix.starts_with("Proxy")) {
                return Ok(());
            }
            let rule: INetFwRule =
                native(CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER))?;
            native(rule.SetName(&name))?;
            native(rule.SetDescription(&BSTR::from(&owner)))?;
            native(rule.SetGrouping(&BSTR::from(GROUP)))?;
            native(rule.SetApplicationName(&BSTR::from(child.exe.to_string_lossy().as_ref())))?;
            native(rule.SetProtocol(protocol))?;
            native(rule.SetLocalPorts(&BSTR::from(port.to_string())))?;
            native(rule.SetLocalAddresses(&BSTR::from(local)))?;
            native(rule.SetRemoteAddresses(&BSTR::from("192.168.137.0/24")))?;
            native(rule.SetDirection(NET_FW_RULE_DIR_IN))?;
            native(rule.SetAction(NET_FW_ACTION_ALLOW))?;
            native(rule.SetProfiles(NET_FW_PROFILE2_ALL.0))?;
            native(rule.SetEnabled(VARIANT_TRUE))?;
            native(rules.Add(&rule))
        });
        if remove {
            complete_cleanup(steps)
        } else {
            for result in steps {
                result?;
            }
            Ok(())
        }
    }
}
fn band_name(band: TetheringWiFiBand) -> Option<&'static str> {
    match band {
        TetheringWiFiBand::Auto => Some("auto"),
        TetheringWiFiBand::TwoPointFourGigahertz => Some("2.4ghz"),
        TetheringWiFiBand::FiveGigahertz => Some("5ghz"),
        TetheringWiFiBand::SixGigahertz => Some("6ghz"),
        _ => None,
    }
}

static BAND_5GHZ_CACHE: Mutex<Option<(Instant, Option<bool>)>> = Mutex::new(None);
static EVENT_11004_CACHE: Mutex<Option<(Instant, Option<u32>)>> = Mutex::new(None);

fn query_band_diagnostics(
    source_guid: Option<&str>,
    is_on: bool,
) -> (Option<String>, Option<bool>) {
    let mut active_band = None;
    let mut band_5ghz_supported = None;
    if let Ok(_apt) = Apartment::new() {
        if let Some(guid) = source_guid
            && let Ok(mgr) = manager(guid)
            && let Ok(cfg) = mgr.GetCurrentAccessPointConfiguration()
        {
            band_5ghz_supported = cfg.IsBandSupported(TetheringWiFiBand::FiveGigahertz).ok();
            if is_on {
                active_band = cfg.Band().ok().and_then(band_name).map(str::to_owned);
            }
        }
        if band_5ghz_supported.is_none() {
            let cached = BAND_5GHZ_CACHE.lock().ok().and_then(|g| {
                g.filter(|(t, _)| t.elapsed() < Duration::from_secs(60))
                    .map(|(_, v)| v)
            });
            if let Some(val) = cached {
                band_5ghz_supported = val;
            } else {
                let queried = NetworkInformation::GetInternetConnectionProfile()
                    .ok()
                    .and_then(|profile| {
                        NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
                    })
                    .and_then(|mgr| mgr.GetCurrentAccessPointConfiguration().ok())
                    .and_then(|cfg| cfg.IsBandSupported(TetheringWiFiBand::FiveGigahertz).ok());
                band_5ghz_supported = queried;
                if let Ok(mut g) = BAND_5GHZ_CACHE.lock() {
                    *g = Some((Instant::now(), queried));
                }
            }
        }
    }
    (active_band, band_5ghz_supported)
}

fn query_recent_11004_count() -> Option<u32> {
    if let Ok(g) = EVENT_11004_CACHE.lock()
        && let Some((ts, val)) = *g
        && ts.elapsed() < Duration::from_secs(15)
    {
        return val;
    }
    let val = read_wlan_11004_events_last_hour();
    if let Ok(mut g) = EVENT_11004_CACHE.lock() {
        *g = Some((Instant::now(), val));
    }
    val
}

fn read_wlan_11004_events_last_hour() -> Option<u32> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    type EvtQueryFn = unsafe extern "system" fn(isize, *const u16, *const u16, u32) -> isize;
    type EvtNextFn = unsafe extern "system" fn(isize, u32, *mut isize, u32, u32, *mut u32) -> i32;
    type EvtCloseFn = unsafe extern "system" fn(isize) -> i32;

    struct EvtFns {
        query: EvtQueryFn,
        next: EvtNextFn,
        close: EvtCloseFn,
    }
    static EVT_FNS: std::sync::OnceLock<Option<EvtFns>> = std::sync::OnceLock::new();
    let fns = EVT_FNS
        .get_or_init(|| {
            let dll: Vec<u16> = "wevtapi.dll".encode_utf16().chain(Some(0)).collect();
            // SAFETY: LOAD_LIBRARY_SEARCH_SYSTEM32 restricts lookup to System32; module stays loaded for process lifetime.
            let module = unsafe {
                LoadLibraryExW(
                    dll.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if module.is_null() {
                return None;
            }
            // SAFETY: fixed ASCII symbol names in system wevtapi.dll match the documented Win32 EVT signatures.
            unsafe {
                let q = GetProcAddress(module, c"EvtQuery".as_ptr().cast())?;
                let n = GetProcAddress(module, c"EvtNext".as_ptr().cast())?;
                let c = GetProcAddress(module, c"EvtClose".as_ptr().cast())?;
                Some(EvtFns {
                    query: std::mem::transmute::<unsafe extern "system" fn() -> isize, EvtQueryFn>(
                        q,
                    ),
                    next: std::mem::transmute::<unsafe extern "system" fn() -> isize, EvtNextFn>(n),
                    close: std::mem::transmute::<unsafe extern "system" fn() -> isize, EvtCloseFn>(
                        c,
                    ),
                })
            }
        })
        .as_ref()?;

    struct EvtHandle {
        handle: isize,
        close: EvtCloseFn,
    }
    impl Drop for EvtHandle {
        fn drop(&mut self) {
            if self.handle != 0 {
                // SAFETY: handle was returned by EvtQuery/EvtNext and is closed exactly once.
                unsafe {
                    (self.close)(self.handle);
                }
            }
        }
    }

    const EVT_QUERY_CHANNEL_PATH: u32 = 0x1;
    const EVT_QUERY_REVERSE_DIRECTION: u32 = 0x200;
    let channel: Vec<u16> = "Microsoft-Windows-WLAN-AutoConfig/Operational"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let xpath: Vec<u16> =
        "*[System[(EventID=11004) and TimeCreated[timediff(@SystemTime) <= 3600000]]]"
            .encode_utf16()
            .chain(Some(0))
            .collect();
    // SAFETY: channel and xpath are NUL-terminated UTF-16 strings; session 0 queries the local log read-only.
    let q_handle = unsafe {
        (fns.query)(
            0,
            channel.as_ptr(),
            xpath.as_ptr(),
            EVT_QUERY_CHANNEL_PATH | EVT_QUERY_REVERSE_DIRECTION,
        )
    };
    if q_handle == 0 {
        return None;
    }
    let query_guard = EvtHandle {
        handle: q_handle,
        close: fns.close,
    };

    let mut total = 0_u32;
    let mut batch = [0_isize; 32];
    while total < 256 {
        let mut returned = 0_u32;
        // SAFETY: batch is writable for 32 isize event handles and returned is a writable u32.
        let ok = unsafe {
            (fns.next)(
                query_guard.handle,
                batch.len() as u32,
                batch.as_mut_ptr(),
                200,
                0,
                &mut returned,
            )
        };
        if ok == 0 || returned == 0 {
            break;
        }
        let count = (returned as usize).min(batch.len());
        for &event_handle in &batch[..count] {
            let _ev = EvtHandle {
                handle: event_handle,
                close: fns.close,
            };
            total = total.saturating_add(1);
        }
    }
    Some(total.min(256))
}

impl HotspotSystem for NativeHotspot {
    fn is_admin(&self) -> bool {
        win32::is_elevated()
    }
    fn spawn(&self, plan: &Plan, commit: &dyn Fn(&Sidecar) -> Result<()>) -> Result<Sidecar> {
        let adapter = adapter_row(&plan.options.tun_device)?;
        ensure_adapter_available(adapter.as_ref(), &plan.options.tun_device)?;
        let args = vec![
            "-d".into(),
            plan.runtime.to_string_lossy().into_owned(),
            "-f".into(),
            plan.config.to_string_lossy().into_owned(),
        ];
        let mut test = vec!["-t".into()];
        test.extend(args.clone());
        if !win32::run(&plan.exe, &test, &plan.root, Duration::from_secs(15))? {
            return Err(error("HOTSPOT_CONFIG", "核心拒绝热点边车配置。"));
        }
        let config_sha256 = crate::hash_file(&plan.config)?;
        let retained = win32::spawn_retained(&plan.exe, &args, &plan.root, true)?;
        let process = retained.process.clone();
        let child = Sidecar {
            pid: process.pid,
            exe: process.exe,
            creation_ticks: process.creation_ticks,
            config_path: plan.config.clone(),
            config_sha256,
            source_guid: String::new(),
            mode: plan.options.mode.clone(),
            root: plan.root.clone(),
            options: plan.options.clone(),
            environment: None,
        };
        if let Err(primary) = commit(&child) {
            let cleanup = retained.terminate(Duration::from_secs(5));
            return Err(commit_failure(primary, cleanup));
        }
        Ok(child)
    }
    fn owns(&self, child: &Sidecar) -> bool {
        win32::process(child.pid)
            .is_some_and(|p| crate::control::hotspot::matches_process(child, &p))
    }
    fn stop_child(&self, child: &Sidecar) -> Result<()> {
        if let Some(process) = win32::process(child.pid) {
            if !self.owns(child) {
                return Err(error(
                    "HOTSPOT_IDENTITY",
                    "边车 PID 已被其他进程使用，未停止。",
                ));
            }
            win32::terminate(&process, Duration::from_secs(5))?;
        }
        Ok(())
    }
    fn prepare_adapter(&self, child: &Sidecar, timeout: Duration) -> Result<String> {
        let _apartment = Apartment::new()?;
        let luid = wait_for_adapter(
            &child.options.tun_device,
            timeout,
            || self.owns(child),
            || adapter_row(&child.options.tun_device),
        )?;
        configure_adapter(luid).map(|g| format!("{g:?}"))
    }
    fn has_profile(&self, guid: &str) -> Result<bool> {
        let _apartment = Apartment::new()?;
        match manager(guid) {
            Ok(_) => Ok(true),
            Err(e) if e.code == "HOTSPOT_SOURCE_MISSING" => Ok(false),
            Err(e) => Err(e),
        }
    }
    fn observe(&self, guid: &str) -> Result<Observation> {
        let _apartment = Apartment::new()?;
        let manager = manager(guid)?;
        let state = match native(manager.TetheringOperationalState())? {
            TetheringOperationalState::On => "on",
            TetheringOperationalState::Off => "off",
            TetheringOperationalState::InTransition => "in_transition",
            _ => "unavailable",
        };
        Ok(Observation {
            state: state.into(),
            clients: native(manager.ClientCount())?,
            max_clients: native(manager.MaxClientCount())?,
        })
    }
    fn capture_environment(&self) -> Result<Environment> {
        let key = RegistryKey::open(false)?;
        Ok(Environment {
            peerless: key.get(w!("PeerlessTimeoutEnabled"))?,
            public_timeout: key.get(w!("PublicConnectionTimeout"))?,
        })
    }
    fn apply_environment(&self, child: &Sidecar) -> Result<()> {
        let _apartment = Apartment::new()?;
        firewall(child, false)?;
        let key = RegistryKey::open(true)?;
        let changes = timeout_changes(|name| key.get(name))?;
        if changes.is_empty() {
            return Ok(());
        }
        // Obtain service access before persisting changes that require a reload.
        let service = ServiceHandle::open_icssvc()?;
        for (name, target) in changes {
            key.set(name, target)?;
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        restart_active_service(
            || service.state(),
            || service.stop(),
            || service.start(),
            || {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return false;
                }
                thread::sleep(Duration::from_millis(100).min(remaining));
                true
            },
        )
    }
    fn restore_environment(&self, child: &Sidecar) -> Result<()> {
        // Timeout values persist across sessions, including cleanup of legacy records.
        let _apartment = Apartment::new()?;
        firewall(child, true)
    }
    fn configure(&self, child: &Sidecar) -> Result<()> {
        let _apartment = Apartment::new()?;
        let manager = manager(&child.source_guid)?;
        let config = native(manager.GetCurrentAccessPointConfiguration())?;
        native(config.SetSsid(&HSTRING::from(&child.options.ssid)))?;
        native(config.SetPassphrase(&HSTRING::from(&child.options.passphrase)))?;
        native(config.SetBand(match child.options.band.as_str() {
            "2.4ghz" => TetheringWiFiBand::TwoPointFourGigahertz,
            "5ghz" => TetheringWiFiBand::FiveGigahertz,
            _ => TetheringWiFiBand::Auto,
        }))?;
        await_winrt!(
            manager.ConfigureAccessPointAsync(&config),
            Duration::from_secs(15)
        )
    }
    fn start(&self, guid: &str, timeout: Duration) -> Result<()> {
        let _apartment = Apartment::new()?;
        let manager = manager(guid)?;
        let result = await_winrt!(manager.StartTetheringAsync(), timeout)?;
        if native(result.Status())? != TetheringOperationStatus::Success {
            return Err(error("HOTSPOT_START", "Windows 拒绝启动热点。"));
        }
        Ok(())
    }
    fn stop(&self, guid: &str, timeout: Duration) -> Result<()> {
        let _apartment = Apartment::new()?;
        let manager = manager(guid)?;
        if native(manager.TetheringOperationalState())? == TetheringOperationalState::Off {
            return Ok(());
        }
        let result = await_winrt!(manager.StopTetheringAsync(), timeout)?;
        if native(result.Status())? != TetheringOperationStatus::Success {
            return Err(error("HOTSPOT_STOP", "Windows 拒绝停止热点。"));
        }
        Ok(())
    }
    fn gateway_status(&self, tun_device: &str) -> Result<(bool, String)> {
        query_gateway_status(tun_device)
    }
    fn check_icssvc_ready(&self) -> Result<()> {
        let Ok(service) = ServiceHandle::open_icssvc_readonly() else {
            return Ok(());
        };
        if service.state().ok() == Some(SERVICE_STOP_PENDING) {
            return Err(error(
                "HOTSPOT_ICSSVC_STOP_PENDING",
                icssvc_stop_pending_message(),
            ));
        }
        Ok(())
    }
    fn diagnostics(
        &self,
        source_guid: Option<&str>,
        tun_device: &str,
        is_on: bool,
    ) -> HotspotDiagnostics {
        let link_speed_mbps = if is_on {
            query_gateway_and_link_speed(tun_device)
                .ok()
                .and_then(|(_, _, speed)| speed)
        } else {
            None
        };
        let (active_band, band_5ghz_supported) = query_band_diagnostics(source_guid, is_on);
        let recent_11004_count = query_recent_11004_count();
        HotspotDiagnostics {
            link_speed_mbps,
            active_band,
            band_5ghz_supported,
            recent_11004_count,
        }
    }
    fn restart_icssvc(&self, timeout: Duration) -> Result<()> {
        let service = ServiceHandle::open_icssvc()?;
        let deadline = Instant::now() + timeout;
        force_restart_service(
            || service.state(),
            || service.stop(),
            || service.start(),
            || {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return false;
                }
                thread::sleep(Duration::from_millis(100).min(remaining));
                true
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed_targets(current: [Option<u32>; 3]) -> Vec<u32> {
        let mut values = current.into_iter();
        let changes = timeout_changes(|_| Ok(values.next().unwrap())).unwrap();
        assert_eq!(values.len(), 0);
        changes.into_iter().map(|(_, value)| value).collect()
    }

    #[test]
    fn icssvc_missing_values_require_all_three_writes_and_reload() {
        assert_eq!(changed_targets([None; 3]), [0, 120, 60]);
    }

    #[test]
    fn icssvc_legacy_zero_requires_only_changed_values_and_reload() {
        assert_eq!(changed_targets([Some(0), None, Some(0)]), [120, 60]);
        assert_eq!(changed_targets([Some(0), Some(120), Some(0)]), [60]);
        assert_eq!(changed_targets([Some(1), Some(120), Some(60)]), [0]);
    }

    #[test]
    fn icssvc_matching_values_skip_writes_and_reload() {
        assert!(changed_targets([Some(0), Some(120), Some(60)]).is_empty());
    }

    // Record the query index at which each command was sent. Zero means never sent.
    fn simulate_icssvc(states: &[SERVICE_STATUS_CURRENT_STATE]) -> (Result<()>, [usize; 2]) {
        use std::cell::Cell;
        let index = Cell::new(0);
        let mut stop_at = 0;
        let mut start_at = 0;
        let result = restart_active_service(
            || {
                let state = states[index.get()];
                index.set(index.get() + 1);
                Ok(state)
            },
            || {
                stop_at = index.get();
                Ok(())
            },
            || {
                start_at = index.get();
                Ok(())
            },
            || index.get() < states.len(),
        );
        assert_eq!(index.get(), states.len());
        (result, [stop_at, start_at])
    }

    #[test]
    fn icssvc_running_waits_for_stopped_then_running() {
        let (result, commands) = simulate_icssvc(&[
            SERVICE_RUNNING,
            SERVICE_STOP_PENDING,
            SERVICE_STOPPED,
            SERVICE_START_PENDING,
            SERVICE_RUNNING,
        ]);
        result.unwrap();
        assert_eq!(commands, [1, 3]);
    }

    #[test]
    fn icssvc_stopped_stays_stopped() {
        let (result, commands) = simulate_icssvc(&[SERVICE_STOPPED]);
        result.unwrap();
        assert_eq!(commands, [0, 0]);
    }

    #[test]
    fn icssvc_pending_transitions_avoid_duplicate_commands() {
        let (result, commands) = simulate_icssvc(&[
            SERVICE_START_PENDING,
            SERVICE_RUNNING,
            SERVICE_STOPPED,
            SERVICE_RUNNING,
        ]);
        result.unwrap();
        assert_eq!(commands, [2, 3]);
        let (result, commands) =
            simulate_icssvc(&[SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_RUNNING]);
        result.unwrap();
        assert_eq!(commands, [0, 2]);
    }

    #[test]
    fn icssvc_timeout_stops_polling_without_reissuing_commands() {
        let (result, commands) = simulate_icssvc(&[SERVICE_RUNNING, SERVICE_STOP_PENDING]);
        let err = result.unwrap_err();
        assert_eq!(err.code, "HOTSPOT_SERVICE_TIMEOUT");
        assert!(err.message.contains("SERVICE_STOP_PENDING"));
        assert!(err.message.contains("svchost"));
        assert_eq!(commands, [1, 0]);
        let (result, commands) =
            simulate_icssvc(&[SERVICE_RUNNING, SERVICE_STOPPED, SERVICE_START_PENDING]);
        assert_eq!(result.unwrap_err().code, "HOTSPOT_SERVICE_TIMEOUT");
        assert_eq!(commands, [1, 2]);
    }

    #[test]
    fn icssvc_start_failure_is_reported() {
        let (result, _) = simulate_icssvc(&[SERVICE_RUNNING, SERVICE_STOPPED, SERVICE_STOPPED]);
        assert_eq!(result.unwrap_err().code, "HOTSPOT_SERVICE_START");
    }

    #[test]
    fn icssvc_legacy_identity_preserves_environment_shape() {
        let mut record = serde_json::json!({
            "pid": 42, "exe": "bin/mihomo.exe", "creation_ticks": 1,
            "config_path": "proxy/runtime/hotspot/sidecar.json", "config_sha256": "test",
            "source_guid": "test", "mode": "normal", "root": ".",
            "options": {"mode": "normal"},
            "environment": {"peerless": null, "public_timeout": 0}
        });
        let child: Sidecar = serde_json::from_value(record.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(child).unwrap()["environment"],
            record["environment"]
        );
        record.as_object_mut().unwrap().remove("environment");
        let child: Sidecar = serde_json::from_value(record).unwrap();
        assert!(child.environment.is_none());
    }

    fn tun_row(luid: u64, ready: bool) -> MIB_IF_ROW2 {
        let mut row = MIB_IF_ROW2 {
            InterfaceLuid: NET_LUID_LH { Value: luid },
            Type: IF_TYPE_PROP_VIRTUAL,
            OperStatus: if ready {
                IfOperStatusUp
            } else {
                IfOperStatusDown
            },
            MediaConnectState: if ready {
                MediaConnectStateConnected
            } else {
                MediaConnectStateUnknown
            },
            ..Default::default()
        };
        for (slot, unit) in row.Alias.iter_mut().zip("HotspotTUN".encode_utf16()) {
            *slot = unit;
        }
        for (slot, unit) in row.Description.iter_mut().zip("Meta Tunnel".encode_utf16()) {
            *slot = unit;
        }
        row
    }

    #[test]
    fn wintun_spawn_allows_only_missing_alias_or_exact_offline_placeholder() {
        let row = tun_row(7, false);
        assert!(ensure_adapter_available(None, "HotspotTUN").is_ok());
        assert!(ensure_adapter_available(Some(&row), "hotspottun").is_ok());
        let mut not_present = row;
        not_present.OperStatus = IfOperStatusNotPresent;
        assert!(ensure_adapter_available(Some(&not_present), "HotspotTUN").is_ok());
        let mut dormant = row;
        dormant.OperStatus = windows::Win32::NetworkManagement::Ndis::IfOperStatusDormant;
        assert_eq!(
            ensure_adapter_available(Some(&dormant), "HotspotTUN")
                .unwrap_err()
                .code,
            "HOTSPOT_ADAPTER_IN_USE"
        );
        assert_eq!(
            ensure_adapter_available(Some(&row), "OtherTUN")
                .unwrap_err()
                .code,
            "HOTSPOT_ADAPTER_IN_USE"
        );
        let active = tun_row(7, true);
        assert_eq!(
            ensure_adapter_available(Some(&active), "HotspotTUN")
                .unwrap_err()
                .code,
            "HOTSPOT_ADAPTER_IN_USE"
        );
        for bit in 0..8 {
            let mut marked = row;
            marked.InterfaceAndOperStatusFlags._bitfield = 1 << bit;
            assert_eq!(
                ensure_adapter_available(Some(&marked), "HotspotTUN")
                    .unwrap_err()
                    .code,
                "HOTSPOT_ADAPTER_IN_USE"
            );
        }
        let mut disconnected = row;
        disconnected.MediaConnectState =
            windows::Win32::NetworkManagement::Ndis::MediaConnectStateDisconnected;
        assert_eq!(
            ensure_adapter_available(Some(&disconnected), "HotspotTUN")
                .unwrap_err()
                .code,
            "HOTSPOT_ADAPTER_IN_USE"
        );
    }

    #[test]
    fn wintun_spawn_rejects_disconnected_physical_and_foreign_virtual_adapters() {
        let mut physical = tun_row(8, false);
        physical.Type = IF_TYPE_IEEE80211;
        physical.InterfaceAndOperStatusFlags._bitfield = 21;
        let mut foreign = tun_row(9, false);
        foreign.Description[0] = b'X' as u16;
        let mut wrong_type = tun_row(10, false);
        wrong_type.Type = IF_TYPE_TUNNEL;
        for row in [physical, foreign, wrong_type] {
            assert_eq!(
                ensure_adapter_available(Some(&row), "HotspotTUN")
                    .unwrap_err()
                    .code,
                "HOTSPOT_ADAPTER_IN_USE"
            );
        }
    }

    #[test]
    fn wintun_meta_tunnel_description_accepts_windows_numbered_suffixes() {
        assert!(is_meta_tunnel_description("Meta Tunnel"));
        assert!(is_meta_tunnel_description("Meta Tunnel #2"));
        assert!(is_meta_tunnel_description("Meta Tunnel #12"));
        for invalid in [
            "Meta Tunnel #",
            "Meta Tunnel #2a",
            "Meta Tunnel 2",
            "Meta Tunnel (Custom)",
            "Hyper-V Virtual Ethernet Adapter #2",
        ] {
            assert!(!is_meta_tunnel_description(invalid), "{invalid}");
        }
        let mut numbered = tun_row(12, false);
        numbered.Description.fill(0);
        for (slot, unit) in numbered
            .Description
            .iter_mut()
            .zip("Meta Tunnel #2".encode_utf16())
        {
            *slot = unit;
        }
        assert!(ensure_adapter_available(Some(&numbered), "HotspotTUN").is_ok());
        numbered.OperStatus = IfOperStatusUp;
        numbered.MediaConnectState = MediaConnectStateConnected;
        let ready = wait_for_adapter(
            "HotspotTUN",
            Duration::from_secs(1),
            || true,
            || Ok(Some(numbered)),
        )
        .unwrap();
        // SAFETY: NET_LUID_LH is a 64-bit union initialized via Value above.
        assert_eq!(unsafe { ready.Value }, 12);
    }

    #[test]
    fn wintun_wait_ignores_offline_luid_until_same_device_is_connected() {
        let mut queries = 0;
        let luid = wait_for_adapter(
            "HotspotTUN",
            Duration::from_secs(2),
            || true,
            || {
                queries += 1;
                let mut row = tun_row(7, queries >= 4);
                if queries == 2 {
                    row.OperStatus = IfOperStatusUp;
                } else if queries == 3 {
                    row.MediaConnectState = MediaConnectStateConnected;
                }
                Ok(Some(row))
            },
        )
        .unwrap();
        assert_eq!(queries, 4);
        // SAFETY: NET_LUID_LH was initialized through Value by the synthetic row.
        assert_eq!(unsafe { luid.Value }, 7);
    }

    #[test]
    fn wintun_wait_uses_recreated_ready_luid_after_old_placeholder_disappears() {
        let mut queries = 0;
        let luid = wait_for_adapter(
            "HotspotTUN",
            Duration::from_secs(2),
            || true,
            || {
                queries += 1;
                Ok(match queries {
                    1 => Some(tun_row(7, false)),
                    2 => None,
                    _ => Some(tun_row(11, true)),
                })
            },
        )
        .unwrap();
        assert_eq!(queries, 3);
        // SAFETY: NET_LUID_LH was initialized through Value by the synthetic row.
        assert_eq!(unsafe { luid.Value }, 11);
    }

    #[test]
    fn wintun_wait_times_out_on_offline_placeholder_without_returning_old_luid() {
        let mut queries = 0;
        let started = Instant::now();
        let result = wait_for_adapter(
            "HotspotTUN",
            Duration::from_millis(20),
            || true,
            || {
                queries += 1;
                Ok(Some(tun_row(7, false)))
            },
        );
        assert_eq!(result.err().unwrap().code, "HOTSPOT_SOURCE_MISSING");
        assert!(queries >= 2);
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn wintun_wait_rejects_physical_alias_replacement_and_query_failure() {
        let mut row = tun_row(7, true);
        row.Type = IF_TYPE_IEEE80211;
        assert_eq!(
            wait_for_adapter(
                "HotspotTUN",
                Duration::from_secs(1),
                || true,
                || Ok(Some(row))
            )
            .err()
            .unwrap()
            .code,
            "HOTSPOT_ADAPTER_IN_USE"
        );
        assert_eq!(
            wait_for_adapter(
                "HotspotTUN",
                Duration::from_secs(1),
                || true,
                || Err(error("HOTSPOT_NETWORK", "synthetic"))
            )
            .err()
            .unwrap()
            .code,
            "HOTSPOT_NETWORK"
        );
    }

    #[test]
    fn wintun_wait_rechecks_owned_child_before_accepting_ready_luid() {
        let mut checks = 0;
        assert_eq!(
            wait_for_adapter(
                "HotspotTUN",
                Duration::from_secs(1),
                || {
                    checks += 1;
                    checks == 1
                },
                || Ok(Some(tun_row(7, true))),
            )
            .err()
            .unwrap()
            .code,
            "HOTSPOT_CORE_EXITED"
        );
        assert_eq!(checks, 2);
        assert_eq!(
            wait_for_adapter(
                "HotspotTUN",
                Duration::from_secs(1),
                || false,
                || panic!("must not query after child exit")
            )
            .err()
            .unwrap()
            .code,
            "HOTSPOT_CORE_EXITED"
        );
    }

    #[test]
    fn cleanup_attempts_every_independent_step_and_keeps_first_error() {
        let mut calls = Vec::new();
        let result = complete_cleanup((0..6).map(|step| {
            calls.push(step);
            if step == 0 {
                Err(error("FOREIGN_RULE", "synthetic"))
            } else if step == 4 {
                Err(error("REGISTRY_FAILURE", "synthetic"))
            } else {
                Ok(())
            }
        }));
        assert_eq!(result.unwrap_err().code, "FOREIGN_RULE");
        assert_eq!(calls, vec![0, 1, 2, 3, 4, 5]);
        assert!(complete_cleanup([Ok(()), Ok(())]).is_ok());
    }

    #[test]
    fn ipv4_ip_helper_rows_set_metric_and_zero_site_prefix_without_struct_references() {
        let luid = NET_LUID_LH { Value: 7 };
        let row = ipv4_interface_row(luid);
        let pointer = row.as_ptr();
        // SAFETY: these scalar fields are initialized; read BOOLEAN bytes as u8 rather than forming invalid bool references.
        unsafe {
            assert_eq!(std::ptr::addr_of!((*pointer).Family).read(), AF_INET);
            assert_eq!(
                std::ptr::addr_of!((*pointer).InterfaceLuid)
                    .cast::<u64>()
                    .read(),
                7
            );
            assert_eq!(
                std::ptr::addr_of!((*pointer).UseAutomaticMetric)
                    .cast::<u8>()
                    .read(),
                0
            );
            assert_eq!(std::ptr::addr_of!((*pointer).Metric).read(), 5000);
            assert_eq!(std::ptr::addr_of!((*pointer).SitePrefixLength).read(), 0);
        }
        let route = ipv4_default_route_row(luid);
        let pointer = route.as_ptr();
        // SAFETY: these scalar fields are initialized; no reference to any BOOLEAN sentinel is formed.
        unsafe {
            assert_eq!(
                std::ptr::addr_of!((*pointer).InterfaceLuid)
                    .cast::<u64>()
                    .read(),
                7
            );
            assert_eq!(std::ptr::addr_of!((*pointer).Metric).read(), 5000);
            assert_eq!(
                std::ptr::addr_of!((*pointer).Protocol).read(),
                MIB_IPPROTO_NETMGMT
            );
            assert_eq!(
                std::ptr::addr_of!((*pointer).DestinationPrefix.PrefixLength).read(),
                0
            );
        }
    }

    #[test]
    fn firewall_missing_rule_hresult_is_exact() {
        assert!(missing_firewall_rule(FIREWALL_RULE_NOT_FOUND_HRESULT));
        for hresult in [
            0x8007_0005_u32 as i32,
            0x8007_0490_u32 as i32,
            0x8000_4005_u32 as i32,
        ] {
            assert!(!missing_firewall_rule(hresult), "{hresult:#x}");
        }
    }

    #[test]
    fn failed_child_reap_is_reported_with_commit_failure() {
        let primary = error("IDENTITY_WRITE", "synthetic");
        assert_eq!(
            commit_failure(primary.clone(), Ok(())).code,
            "IDENTITY_WRITE"
        );
        let combined = commit_failure(primary, Err(error("CHILD_TERMINATE", "synthetic")));
        assert_eq!(combined.code, "HOTSPOT_ROLLBACK_FAILED");
        assert!(combined.message.contains("CHILD_TERMINATE"));
    }

    fn simulate_force_icssvc(states: &[SERVICE_STATUS_CURRENT_STATE]) -> (Result<()>, [usize; 2]) {
        use std::cell::Cell;
        let index = Cell::new(0);
        let mut stop_at = 0;
        let mut start_at = 0;
        let result = force_restart_service(
            || {
                let state = states[index.get()];
                index.set(index.get() + 1);
                Ok(state)
            },
            || {
                stop_at = index.get();
                Ok(())
            },
            || {
                start_at = index.get();
                Ok(())
            },
            || index.get() < states.len(),
        );
        assert_eq!(index.get(), states.len());
        (result, [stop_at, start_at])
    }

    #[test]
    fn force_icssvc_restarts_from_running_and_starts_from_stopped() {
        let (result, commands) = simulate_force_icssvc(&[
            SERVICE_RUNNING,
            SERVICE_STOP_PENDING,
            SERVICE_STOPPED,
            SERVICE_START_PENDING,
            SERVICE_RUNNING,
        ]);
        result.unwrap();
        assert_eq!(commands, [1, 3]);

        let (result, commands) =
            simulate_force_icssvc(&[SERVICE_STOPPED, SERVICE_START_PENDING, SERVICE_RUNNING]);
        result.unwrap();
        assert_eq!(commands, [0, 1]);

        let (result, commands) = simulate_force_icssvc(&[SERVICE_STOPPED, SERVICE_START_PENDING]);
        assert_eq!(result.unwrap_err().code, "HOTSPOT_SERVICE_TIMEOUT");
        assert_eq!(commands, [0, 1]);
    }

    #[test]
    fn gateway_evaluation_detects_ready_apipa_and_excludes_loopback_and_tun() {
        let make_row = |ip: [u8; 4],
                        prefix_length: u8,
                        if_type: u32,
                        oper_status: IF_OPER_STATUS,
                        alias: &str,
                        description: &str,
                        is_meta_tun: bool| GatewayRow {
            ip: Ipv4Addr::from(ip),
            prefix_length,
            if_type,
            oper_status,
            alias: alias.into(),
            description: description.into(),
            is_meta_tun,
            transmit_link_speed: 0,
            receive_link_speed: 0,
        };

        // 192.168.137.1/24 on Up Wi-Fi Direct virtual adapter => ready
        let ready = vec![
            make_row(
                [127, 0, 0, 1],
                8,
                IF_TYPE_SOFTWARE_LOOPBACK,
                IfOperStatusUp,
                "Loopback",
                "Loopback",
                false,
            ),
            make_row(
                [198, 18, 0, 1],
                30,
                IF_TYPE_PROP_VIRTUAL,
                IfOperStatusUp,
                "HotspotTUN",
                "Meta Tunnel",
                true,
            ),
            make_row(
                [192, 168, 137, 1],
                24,
                IF_TYPE_IEEE80211,
                IfOperStatusUp,
                "本地连接* 10",
                "Microsoft Wi-Fi Direct Virtual Adapter",
                false,
            ),
        ];
        assert_eq!(
            evaluate_gateway_rows(&ready, "HotspotTUN"),
            (true, "192.168.137.1".into())
        );

        // APIPA 169.254.x.x on Up Wi-Fi Direct virtual adapter => redacted diagnostic
        let apipa = vec![make_row(
            [169, 254, 42, 99],
            16,
            IF_TYPE_IEEE80211,
            IfOperStatusUp,
            "本地连接* 10",
            "Microsoft Wi-Fi Direct Virtual Adapter",
            false,
        )];
        assert_eq!(
            evaluate_gateway_rows(&apipa, "HotspotTUN"),
            (false, "169.254.x.x".into())
        );

        // 192.168.137.1 on HotspotTUN or Loopback or Down interface => ignored
        let ignored = vec![
            make_row(
                [192, 168, 137, 1],
                24,
                IF_TYPE_PROP_VIRTUAL,
                IfOperStatusUp,
                "HotspotTUN",
                "Meta Tunnel",
                true,
            ),
            make_row(
                [192, 168, 137, 1],
                24,
                IF_TYPE_SOFTWARE_LOOPBACK,
                IfOperStatusUp,
                "Loopback",
                "Loopback",
                false,
            ),
            make_row(
                [192, 168, 137, 1],
                24,
                IF_TYPE_IEEE80211,
                IfOperStatusDown,
                "本地连接* 10",
                "Microsoft Wi-Fi Direct Virtual Adapter",
                false,
            ),
            make_row(
                [192, 168, 137, 1],
                32,
                IF_TYPE_IEEE80211,
                IfOperStatusUp,
                "本地连接* 11",
                "Microsoft Wi-Fi Direct Virtual Adapter",
                false,
            ),
        ];
        assert_eq!(
            evaluate_gateway_rows(&ignored, "HotspotTUN"),
            (false, String::new())
        );

        // Non-WiFi Hyper-V Virtual Ethernet APIPA should not be misreported as hotspot Wi-Fi APIPA
        let unrelated_apipa = vec![make_row(
            [169, 254, 1, 2],
            16,
            IF_TYPE_ETHERNET_CSMACD,
            IfOperStatusUp,
            "vEthernet (Default Switch)",
            "Hyper-V Virtual Ethernet Adapter",
            false,
        )];
        assert_eq!(
            evaluate_gateway_rows(&unrelated_apipa, "HotspotTUN"),
            (false, String::new())
        );

        let mut fast_ap = make_row(
            [192, 168, 137, 1],
            24,
            IF_TYPE_IEEE80211,
            IfOperStatusUp,
            "Wi-Fi Direct",
            "Microsoft Wi-Fi Direct Virtual Adapter",
            false,
        );
        fast_ap.transmit_link_speed = 866_000_000;
        fast_ap.receive_link_speed = 433_000_000;
        assert_eq!(
            evaluate_gateway_and_link_speed(&[fast_ap.clone()], "HotspotTUN"),
            (true, "192.168.137.1".into(), Some(866))
        );
        fast_ap.transmit_link_speed = u64::MAX;
        fast_ap.receive_link_speed = 0;
        assert_eq!(
            evaluate_gateway_and_link_speed(&[fast_ap], "HotspotTUN"),
            (true, "192.168.137.1".into(), None)
        );
    }
}

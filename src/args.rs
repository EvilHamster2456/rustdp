//! Построение командной строки xfreerdp3 из профиля сессии
//! и обратный разбор (импорт) существующей командной строки.

use crate::model::*;

/// Собирает аргументы xfreerdp для профиля.
///
/// `password` — пароль для текущего подключения (из хранилища или диалога),
/// добавляется как `/p:…`. Если `None` — флаг не добавляется и xfreerdp
/// сам запросит пароль.
pub fn build_args(p: &SessionProfile, password: Option<&str>) -> Vec<String> {
    build_args_masked(p, password, false)
}

/// То же, но с маскированием паролей (для предпросмотра).
pub fn build_args_masked(
    p: &SessionProfile,
    password: Option<&str>,
    mask: bool,
) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    let pw = |s: &str| -> String {
        if mask {
            "••••••••".to_string()
        } else {
            s.to_string()
        }
    };

    // --- Учётные данные -----------------------------------------------------
    if let Some(u) = nonempty(&p.username) {
        a.push(format!("/u:{}", u));
    }
    if let Some(d) = nonempty(&p.domain) {
        a.push(format!("/d:{}", d));
    }
    if let Some(pw_value) = password {
        a.push(format!("/p:{}", pw(pw_value)));
    }

    // --- Шлюз и прокси ------------------------------------------------------
    if let Some(gw) = &p.network.gateway {
        if !gw.host.is_empty() {
            let mut parts = vec![format!("g:{}", gw.host)];
            if let Some(port) = gw.port {
                parts[0].push_str(&format!(":{port}"));
            }
            if let Some(u) = nonempty(&gw.username) {
                parts.push(format!("u:{}", u));
            }
            if let Some(d) = nonempty(&gw.domain) {
                parts.push(format!("d:{}", d));
            }
            if let Some(gpw) = nonempty(&gw.password) {
                parts.push(format!("p:{}", pw(&gpw)));
            }
            if let Some(m) = nonempty(&gw.usage_method) {
                parts.push(format!("usage-method:{}", m));
            }
            if let Some(t) = nonempty(&gw.gw_type) {
                parts.push(format!("type:{}", t));
            }
            a.push(format!("/gateway:{}", parts.join(",")));
        }
    }
    if let Some(proxy) = nonempty(&p.network.proxy) {
        a.push(format!("/proxy:{}", proxy));
    }

    // --- Экран --------------------------------------------------------------
    let d = &p.display;
    if d.fullscreen {
        a.push("+f".into());
    }
    match tri(d.decorations) {
        Some(false) => a.push("-decorations".into()),
        _ => {}
    }
    if let Some(t) = nonempty(&d.title) {
        a.push(format!("/t:{}", t));
    }
    match d.size_mode {
        SizeMode::Default => {}
        SizeMode::DynamicResolution => a.push("+dynamic-resolution".into()),
        SizeMode::SmartSizing => match (d.width, d.height) {
            (Some(w), Some(h)) => a.push(format!("/smart-sizing:{w}x{h}")),
            _ => a.push("+smart-sizing".into()),
        },
        SizeMode::Fixed => {
            if let Some(w) = d.width {
                a.push(format!("/w:{}", w));
            }
            if let Some(h) = d.height {
                a.push(format!("/h:{}", h));
            }
        }
        SizeMode::Percent => {
            if let Some(pc) = d.percent {
                a.push(format!("/size:{}%", pc));
            }
        }
    }
    if d.multimon {
        if d.multimon_force {
            a.push("/multimon:force".into());
        } else {
            a.push("+multimon".into());
        }
    }
    if d.span {
        a.push("+span".into());
    }
    if let Some(m) = nonempty(&d.monitors) {
        a.push(format!("/monitors:{}", m));
    }
    if d.workarea {
        a.push("+workarea".into());
    }
    if let Some(o) = d.orientation {
        a.push(format!("/orientation:{}", o));
    }
    if let Some(bpp) = d.bpp {
        a.push(format!("/bpp:{}", bpp));
    }
    if let Some(s) = d.scale {
        a.push(format!("/scale:{}", s));
    }
    if let Some(gdi) = d.gdi {
        a.push(format!("/gdi:{}", match gdi {
            GdiMode::Sw => "sw",
            GdiMode::Hw => "hw",
        }));
    }
    if tri(d.grab_keyboard) == Some(false) {
        a.push("-grab-keyboard".into());
    }
    if tri(d.toggle_fullscreen) == Some(false) {
        a.push("-toggle-fullscreen".into());
    }
    if let Some(pos) = nonempty(&d.window_position) {
        a.push(format!("/window-position:{}", pos));
    }

    // --- Производительность -------------------------------------------------
    let pf = &p.performance;
    tri_flag(&mut a, pf.wallpaper, "wallpaper");
    tri_flag(&mut a, pf.fonts, "fonts");
    tri_flag(&mut a, pf.themes, "themes");
    if pf.aero {
        a.push("+aero".into());
    }
    if pf.window_drag {
        a.push("+window-drag".into());
    }
    if pf.menu_anims {
        a.push("+menu-anims".into());
    }
    tri_flag(&mut a, pf.compression, "compression");
    if let Some(l) = pf.compression_level {
        a.push(format!("/compression-level:{}", l));
    }
    if let Some(n) = pf.network {
        a.push(format!("/network:{}", network_str(n)));
    }
    if pf.rfx {
        a.push("+rfx".into());
    }
    if let Some(m) = nonempty(&pf.rfx_mode) {
        a.push(format!("/rfx-mode:{}", m));
    }
    if pf.nsc {
        a.push("+nsc".into());
    }
    if pf.jpeg {
        a.push("+jpeg".into());
    }
    if let Some(q) = pf.jpeg_quality {
        a.push(format!("/jpeg-quality:{}", q));
    }
    if pf.video {
        a.push("+video".into());
    }
    if pf.gfx {
        let mut parts = Vec::new();
        if let Some(c) = pf.gfx_codec {
            parts.push(match c {
                GfxCodec::Progressive => "progressive".to_string(),
                GfxCodec::Rfx => "RFX".to_string(),
                GfxCodec::Avc420 => "AVC420".to_string(),
                GfxCodec::Avc444 => "AVC444".to_string(),
            });
        }
        if let Some(tc) = pf.gfx_thin_client {
            parts.push(format!("thin-client:{}", on_off(tc)));
        }
        if parts.is_empty() {
            a.push("/gfx".into());
        } else {
            a.push(format!("/gfx:{}", parts.join(",")));
        }
    }
    if let Some(n) = pf.frame_ack {
        a.push(format!("/frame-ack:{}", n));
    }
    if pf.async_update {
        a.push("+async-update".into());
    }
    if pf.async_channels {
        a.push("+async-channels".into());
    }
    if pf.relax_order_checks {
        a.push("+relax-order-checks".into());
    }
    if tri(pf.suppress_output) == Some(false) {
        a.push("-suppress-output".into());
    }

    // --- Ввод и локаль ------------------------------------------------------
    let inp = &p.input;
    let mut kbd = Vec::new();
    if let Some(v) = nonempty(&inp.kbd_layout) {
        kbd.push(format!("layout:{}", v));
    }
    if let Some(v) = nonempty(&inp.kbd_lang) {
        kbd.push(format!("lang:{}", v));
    }
    if let Some(v) = inp.kbd_fn_key {
        kbd.push(format!("fn-key:{}", v));
    }
    if let Some(v) = inp.kbd_type {
        kbd.push(format!("type:{}", v));
    }
    if let Some(v) = inp.kbd_subtype {
        kbd.push(format!("subtype:{}", v));
    }
    if let Some(v) = inp.kbd_unicode {
        kbd.push(format!("unicode:{}", on_off(v)));
    }
    if !kbd.is_empty() {
        a.push(format!("/kbd:{}", kbd.join(",")));
    }
    let mut mouse = Vec::new();
    if let Some(v) = inp.mouse_relative {
        mouse.push(format!("relative:{}", on_off(v)));
    }
    if let Some(v) = inp.mouse_grab {
        mouse.push(format!("grab:{}", on_off(v)));
    }
    if !mouse.is_empty() {
        a.push(format!("/mouse:{}", mouse.join(",")));
    }
    if tri(inp.mouse_motion) == Some(false) {
        a.push("-mouse-motion".into());
    }
    if inp.multitouch {
        a.push("+multitouch".into());
    }
    if inp.gestures {
        a.push("+gestures".into());
    }
    if inp.unmap_buttons {
        a.push("+unmap-buttons".into());
    }
    if let Some(secs) = inp.prevent_session_lock {
        if secs > 0 {
            a.push(format!("/prevent-session-lock:{}", secs));
        }
    }
    if let Some(tz) = nonempty(&inp.timezone) {
        a.push(format!("/timezone:{}", tz));
    }

    // --- Устройства и перенаправление ----------------------------------------
    let dv = &p.devices;
    if tri(dv.clipboard) == Some(false) {
        a.push("-clipboard".into());
    } else if dv.clipboard_direction.is_some() || dv.clipboard_files.is_some() {
        let mut parts = Vec::new();
        if let Some(dir) = dv.clipboard_direction {
            parts.push(format!("direction-to:{}", direction_str(dir)));
        }
        if let Some(dir) = dv.clipboard_files {
            parts.push(format!("files-to:{}", direction_str(dir)));
        }
        a.push(format!("/clipboard:{}", parts.join(",")));
    }
    if let Some(mode) = dv.audio_mode {
        a.push(format!("/audio-mode:{}", match mode {
            AudioMode::None => "none",
            AudioMode::Redirect => "redirect",
            AudioMode::Server => "server",
        }));
    }
    if dv.sound {
        let mut parts = Vec::new();
        if let Some(v) = nonempty(&dv.sound_opts.sys) {
            parts.push(format!("sys:{}", v));
        }
        if let Some(v) = nonempty(&dv.sound_opts.dev) {
            parts.push(format!("dev:{}", v));
        }
        if let Some(v) = dv.sound_opts.latency {
            parts.push(format!("latency:{}", v));
        }
        if let Some(v) = dv.sound_opts.quality {
            parts.push(format!("quality:{}", v));
        }
        if parts.is_empty() {
            a.push("/sound".into());
        } else {
            a.push(format!("/sound:{}", parts.join(",")));
        }
    }
    if dv.microphone {
        let mut parts = Vec::new();
        if let Some(v) = nonempty(&dv.mic_opts.sys) {
            parts.push(format!("sys:{}", v));
        }
        if let Some(v) = nonempty(&dv.mic_opts.dev) {
            parts.push(format!("dev:{}", v));
        }
        if parts.is_empty() {
            a.push("/microphone".into());
        } else {
            a.push(format!("/microphone:{}", parts.join(",")));
        }
    }
    for drive in &dv.drives {
        if !drive.name.is_empty() && !drive.path.is_empty() {
            a.push(format!("/drive:{},{}", drive.name, drive.path));
        }
    }
    if dv.all_drives {
        a.push("+drives".into());
    }
    if dv.home_drive {
        a.push("+home-drive".into());
    }
    if dv.printer {
        let mut parts = Vec::new();
        if let Some(n) = nonempty(&dv.printer_name) {
            parts.push(n.clone());
        }
        if let Some(dr) = nonempty(&dv.printer_driver) {
            parts.push(dr.clone());
        }
        if dv.printer_default {
            parts.push("default".into());
        }
        if parts.is_empty() {
            a.push("+printer".into());
        } else {
            a.push(format!("/printer:{}", parts.join(",")));
        }
    }
    if let Some(s) = &dv.serial {
        let mut parts = Vec::new();
        if let Some(n) = nonempty(&s.name) {
            parts.push(n.clone());
        }
        if let Some(path) = nonempty(&s.path) {
            parts.push(path.clone());
        }
        if let Some(dr) = nonempty(&s.driver) {
            parts.push(dr.clone());
        }
        if s.permissive {
            parts.push("permissive".into());
        }
        if !parts.is_empty() {
            a.push(format!("/serial:{}", parts.join(",")));
        }
    }
    if let Some(s) = &dv.parallel {
        let mut parts = Vec::new();
        if let Some(n) = nonempty(&s.name) {
            parts.push(n.clone());
        }
        if let Some(path) = nonempty(&s.path) {
            parts.push(path.clone());
        }
        if !parts.is_empty() {
            a.push(format!("/parallel:{}", parts.join(",")));
        }
    }
    if dv.smartcard_enabled {
        match nonempty(&dv.smartcard) {
            Some(f) => a.push(format!("/smartcard:{}", f)),
            None => a.push("+smartcard".into()),
        }
    } else if let Some(f) = nonempty(&dv.smartcard) {
        a.push(format!("/smartcard:{}", f));
    }
    if let Some(usb) = &dv.usb {
        let mut parts = Vec::new();
        if usb.debug {
            parts.push("dbg".into());
        }
        if let Some(ids) = nonempty(&usb.ids) {
            parts.push(format!("id:{}", ids));
        }
        if let Some(addrs) = nonempty(&usb.addrs) {
            parts.push(format!("addr:{}", addrs));
        }
        if usb.auto_redirect {
            parts.push("auto".into());
        }
        if !parts.is_empty() {
            a.push(format!("/usb:{}", parts.join(",")));
        }
    }
    if dv.ssh_agent {
        a.push("+ssh-agent".into());
    }

    // --- Сеть и безопасность --------------------------------------------------
    let n = &p.network;
    if let Some(sec) = n.security_protocol {
        if sec != SecurityProtocol::Negotiate {
            a.push(format!("/sec:{}", match sec {
                SecurityProtocol::Negotiate => "negotiate",
                SecurityProtocol::Rdp => "rdp",
                SecurityProtocol::Tls => "tls",
                SecurityProtocol::Nla => "nla",
                SecurityProtocol::Ext => "ext",
                SecurityProtocol::Aad => "aad",
            }));
        }
    }
    let mut cert = Vec::new();
    match n.cert_policy {
        CertPolicy::Default => {}
        CertPolicy::Tofu => cert.push("tofu".to_string()),
        CertPolicy::Ignore => cert.push("ignore".to_string()),
        CertPolicy::Deny => cert.push("deny".to_string()),
        CertPolicy::Name => {
            if let Some(nm) = nonempty(&n.cert_name) {
                cert.push(format!("name:{}", nm));
            }
        }
    }
    if let Some(fp) = nonempty(&n.cert_fingerprint) {
        cert.push(format!("fingerprint:{}", fp));
    }
    if !cert.is_empty() {
        a.push(format!("/cert:{}", cert.join(",")));
    }
    if let Some(l) = n.tls_seclevel {
        a.push(format!("/tls:seclevel:{}", l));
    }
    if let Some(e) = n.tls_enforce {
        a.push(format!("/tls:enforce:{}", match e {
            TlsEnforce::Ssl3 => "ssl3",
            TlsEnforce::V1_0 => "1.0",
            TlsEnforce::V1_1 => "1.1",
            TlsEnforce::V1_2 => "1.2",
            TlsEnforce::V1_3 => "1.3",
        }));
    }
    if let Some(t) = n.timeout {
        a.push(format!("/timeout:{}", t));
    }
    if n.auto_reconnect {
        a.push("+auto-reconnect".into());
    }
    if let Some(r) = n.auto_reconnect_max_retries {
        a.push(format!("/auto-reconnect-max-retries:{}", r));
    }
    if n.restricted_admin {
        a.push("+restricted-admin".into());
    }
    if let Some(hash) = nonempty(&n.pth) {
        a.push(format!("/pth:{}", pw(&hash)));
    }
    match n.ip_preference {
        IpPreference::Default => {}
        IpPreference::Ipv4 => a.push("/ipv4".into()),
        IpPreference::Ipv4Force => a.push("/ipv4:force".into()),
        IpPreference::Ipv6 => a.push("/ipv6".into()),
        IpPreference::Ipv6Force => a.push("/ipv6:force".into()),
    }

    // --- RemoteApp / оболочка --------------------------------------------------
    let ra = &p.remote_app;
    if ra.enabled {
        let mut parts = Vec::new();
        if let Some(prog) = nonempty(&ra.program) {
            parts.push(format!("program:{}", prog));
        }
        if let Some(cmd) = nonempty(&ra.cmd) {
            parts.push(format!("cmd:{}", cmd));
        }
        if let Some(f) = nonempty(&ra.file) {
            parts.push(format!("file:{}", f));
        }
        if let Some(g) = nonempty(&ra.guid) {
            parts.push(format!("guid:{}", g));
        }
        if let Some(i) = nonempty(&ra.icon) {
            parts.push(format!("icon:{}", i));
        }
        if let Some(nm) = nonempty(&ra.name) {
            parts.push(format!("name:{}", nm));
        }
        if let Some(w) = nonempty(&ra.workdir) {
            parts.push(format!("workdir:{}", w));
        }
        if let Some(h) = ra.hidef {
            parts.push(format!("hidef:{}", on_off(h)));
        }
        if !parts.is_empty() {
            a.push(format!("/app:{}", parts.join(",")));
        }
    }
    if let Some(s) = nonempty(&ra.shell) {
        a.push(format!("/shell:{}", s));
    }
    if let Some(s) = nonempty(&ra.shell_dir) {
        a.push(format!("/shell-dir:{}", s));
    }

    // --- Прочее ------------------------------------------------------------------
    if p.misc.admin_session {
        a.push("+admin".into());
    }
    if let Some(h) = nonempty(&p.misc.client_hostname) {
        a.push(format!("/client-hostname:{}", h));
    }
    if let Some(b) = p.misc.client_build {
        a.push(format!("/client-build-number:{}", b));
    }
    if let Some(l) = nonempty(&p.misc.load_balance_info) {
        a.push(format!("/load-balance-info:{}", l));
    }
    if let Some(l) = nonempty(&p.misc.log_level) {
        a.push(format!("/log-level:{}", l));
    }

    // --- Пользовательские аргументы (весь остальной функционал FreeRDP) ----------
    a.extend(p.extra_args.iter().cloned());

    // --- Адрес сервера (в конце, как в примерах FreeRDP) -------------------------
    if !p.host.trim().is_empty() {
        a.push(format!("/v:{}", p.host.trim()));
        if let Some(port) = p.port {
            a.push(format!("/port:{}", port));
        }
    }
    a
}

// ---------------------------------------------------------------------------
// Импорт командной строки
// ---------------------------------------------------------------------------

/// Результат импорта командной строки.
pub struct ImportResult {
    pub profile: SessionProfile,
    /// Аргументы, которые не удалось разобрать (сохранены в extra_args).
    pub unknown: Vec<String>,
}

/// Разбивает командную строку на аргументы.
///
/// Отличается от обычного shell-разбора: обратная косая черта является
/// обычным символом (важно для `ДОМЕН\пользователь`), а пробелы внутри
/// аргументов экранируются одинарными или двойными кавычками.
fn tokenize(cmdline: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut started = false;

    for ch in cmdline.chars() {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                started = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                started = true;
            }
            c if c.is_whitespace() && !in_single && !in_double => {
                if started {
                    tokens.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if in_single || in_double {
        return Err("Незакрытая кавычка в командной строке".into());
    }
    if started {
        tokens.push(cur);
    }
    Ok(tokens)
}

/// Разбирает командную строку xfreerdp в профиль сессии.
///
/// Поддерживаются основные флаги FreeRDP 3.x; нераспознанные аргументы
/// сохраняются в `extra_args`, так что импортированная команда продолжает
/// работать в полном объёме.
pub fn parse_command(cmdline: &str) -> Result<ImportResult, String> {
    let mut tokens = tokenize(cmdline.trim())?;
    if tokens.is_empty() {
        return Err("Командная строка пуста".into());
    }

    // Убираем имя бинарника, если оно указано.
    let first = tokens[0].clone();
    let is_binary = first.contains("freerdp")
        && !first.starts_with('/')
        && !first.starts_with('-')
        && !first.starts_with('+');
    if is_binary {
        tokens.remove(0);
    }

    let mut p = SessionProfile::default();
    p.display.size_mode = SizeMode::Default;
    p.network.cert_policy = CertPolicy::Default;
    let mut unknown: Vec<String> = Vec::new();

    let mut t = tokens.into_iter().peekable();
    while let Some(tok) = t.next() {
        // Флаги-переключатели: +flag / -flag / /flag
        let (sign, flag) = if let Some(f) = tok.strip_prefix('+') {
            ('+', f)
        } else if let Some(f) = tok.strip_prefix('-') {
            ('-', f)
        } else if let Some(f) = tok.strip_prefix('/') {
            ('+', f) // '/' — синоним '+'
        } else {
            unknown.push(tok);
            continue;
        };

        // Значение, если флаг вида «имя:значение».
        let (key, value) = match flag.split_once(':') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (flag, None),
        };
        let val = || value.clone().unwrap_or_default();
        let num: Option<u64> = value.as_deref().and_then(|v| v.parse().ok());

        match key {
            // ---- Подключение ----
            "v" => {
                if let Some(v) = value {
                    if let Some((host, port)) = v.rsplit_once(':') {
                        if !host.is_empty() && port.parse::<u16>().is_ok() && !host.contains("::") {
                            p.host = host.to_string();
                            p.port = port.parse().ok();
                            continue;
                        }
                    }
                    p.host = v;
                }
            }
            "port" => p.port = num.and_then(|n| u16::try_from(n).ok()),
            "u" => {
                if let Some(v) = value {
                    // Форматы DOMAIN\user и user@domain
                    if let Some((dom, user)) = v.split_once('\\') {
                        p.domain = Some(dom.to_string());
                        p.username = Some(user.to_string());
                    } else if let Some((user, dom)) = v.rsplit_once('@') {
                        p.username = Some(user.to_string());
                        p.domain = Some(dom.to_string());
                    } else {
                        p.username = Some(v);
                    }
                }
            }
            "d" => p.domain = value,
            "p" => {
                p.password = value;
                if p.password.is_some() {
                    p.password_storage = PasswordStorage::ConfigFile;
                }
            }
            "t" => p.display.title = value,
            "admin" => p.misc.admin_session = sign != '-',
            "timeout" => p.network.timeout = num,

            // ---- Экран ----
            "f" => p.display.fullscreen = sign != '-',
            "decorations" => p.display.decorations = Some(sign != '-'),
            "dynamic-resolution" => {
                p.display.size_mode = SizeMode::DynamicResolution;
            }
            "smart-sizing" => {
                p.display.size_mode = SizeMode::SmartSizing;
                if let Some(v) = &value {
                    if let Some((w, h)) = v.split_once('x') {
                        p.display.width = w.parse().ok();
                        p.display.height = h.parse().ok();
                    }
                }
            }
            "w" => {
                p.display.width = num.map(|n| n as u32);
                if p.display.size_mode == SizeMode::Default {
                    p.display.size_mode = SizeMode::Fixed;
                }
            }
            "h" => {
                p.display.height = num.map(|n| n as u32);
                if p.display.size_mode == SizeMode::Default {
                    p.display.size_mode = SizeMode::Fixed;
                }
            }
            "size" => {
                if let Some(v) = &value {
                    if let Some(pc) = v.strip_suffix('%') {
                        p.display.size_mode = SizeMode::Percent;
                        p.display.percent = pc.parse().ok();
                    } else if let Some((w, h)) = v.split_once('x') {
                        p.display.size_mode = SizeMode::Fixed;
                        p.display.width = w.parse().ok();
                        p.display.height = h.parse().ok();
                    }
                }
            }
            "multimon" => {
                p.display.multimon = true;
                p.display.multimon_force = value.as_deref() == Some("force");
            }
            "span" => p.display.span = sign != '-',
            "monitors" => p.display.monitors = value,
            "workarea" => p.display.workarea = sign != '-',
            "orientation" => p.display.orientation = num.map(|n| n as u16),
            "bpp" => p.display.bpp = num.map(|n| n as u32),
            "scale" => p.display.scale = num.map(|n| n as u32),
            "gdi" => {
                p.display.gdi = match value.as_deref() {
                    Some("sw") => Some(GdiMode::Sw),
                    Some("hw") => Some(GdiMode::Hw),
                    _ => None,
                }
            }
            "grab-keyboard" => p.display.grab_keyboard = Some(sign != '-'),
            "toggle-fullscreen" => p.display.toggle_fullscreen = Some(sign != '-'),
            "window-position" => p.display.window_position = value,

            // ---- Производительность ----
            "wallpaper" => p.performance.wallpaper = Some(sign != '-'),
            "fonts" => p.performance.fonts = Some(sign != '-'),
            "themes" => p.performance.themes = Some(sign != '-'),
            "aero" => p.performance.aero = sign != '-',
            "window-drag" => p.performance.window_drag = sign != '-',
            "menu-anims" => p.performance.menu_anims = sign != '-',
            "compression" => p.performance.compression = Some(sign != '-'),
            "compression-level" => p.performance.compression_level = num.map(|n| n as u8),
            "network" => {
                p.performance.network = match value.as_deref() {
                    Some("modem") => Some(NetworkType::Modem),
                    Some("broadband") => Some(NetworkType::Broadband),
                    Some("broadband-low") => Some(NetworkType::BroadbandLow),
                    Some("broadband-high") => Some(NetworkType::BroadbandHigh),
                    Some("wan") => Some(NetworkType::Wan),
                    Some("lan") => Some(NetworkType::Lan),
                    Some("auto") => Some(NetworkType::Auto),
                    _ => None,
                }
            }
            "rfx" => p.performance.rfx = sign != '-',
            "rfx-mode" => p.performance.rfx_mode = value,
            "nsc" => p.performance.nsc = sign != '-',
            "jpeg" => p.performance.jpeg = sign != '-',
            "jpeg-quality" => p.performance.jpeg_quality = num.map(|n| n as u8),
            "video" => p.performance.video = sign != '-',
            "gfx" => {
                p.performance.gfx = true;
                if let Some(v) = &value {
                    for part in v.split(',') {
                        match part {
                            "RFX" => p.performance.gfx_codec = Some(GfxCodec::Rfx),
                            "AVC420" => p.performance.gfx_codec = Some(GfxCodec::Avc420),
                            "AVC444" => p.performance.gfx_codec = Some(GfxCodec::Avc444),
                            "progressive" => p.performance.gfx_codec = Some(GfxCodec::Progressive),
                            s if s.starts_with("thin-client:") => {
                                p.performance.gfx_thin_client =
                                    Some(s.ends_with(":on"));
                            }
                            _ => {}
                        }
                    }
                }
            }
            "frame-ack" => p.performance.frame_ack = num.map(|n| n as u32),
            "async-update" => p.performance.async_update = sign != '-',
            "async-channels" => p.performance.async_channels = sign != '-',
            "relax-order-checks" => p.performance.relax_order_checks = sign != '-',
            "suppress-output" => p.performance.suppress_output = Some(sign != '-'),

            // ---- Ввод ----
            "kbd" => {
                if let Some(v) = &value {
                    for part in v.split(',') {
                        if let Some(x) = part.strip_prefix("layout:") {
                            p.input.kbd_layout = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("lang:") {
                            p.input.kbd_lang = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("fn-key:") {
                            p.input.kbd_fn_key = x.parse().ok();
                        } else if let Some(x) = part.strip_prefix("type:") {
                            p.input.kbd_type = x.parse().ok();
                        } else if let Some(x) = part.strip_prefix("subtype:") {
                            p.input.kbd_subtype = x.parse().ok();
                        } else if let Some(x) = part.strip_prefix("unicode:") {
                            p.input.kbd_unicode = Some(x == "on");
                        }
                    }
                }
            }
            "mouse" => {
                if let Some(v) = &value {
                    for part in v.split(',') {
                        if let Some(x) = part.strip_prefix("relative:") {
                            p.input.mouse_relative = Some(x == "on");
                        } else if let Some(x) = part.strip_prefix("grab:") {
                            p.input.mouse_grab = Some(x == "on");
                        }
                    }
                }
            }
            "mouse-motion" => p.input.mouse_motion = Some(sign != '-'),
            "mouse-relative" => p.input.mouse_relative = Some(sign != '-'),
            "multitouch" => p.input.multitouch = sign != '-',
            "gestures" => p.input.gestures = sign != '-',
            "unmap-buttons" => p.input.unmap_buttons = sign != '-',
            "prevent-session-lock" => p.input.prevent_session_lock = num.map(|n| n as u32),
            "timezone" => p.input.timezone = value,

            // ---- Устройства ----
            "clipboard" => {
                if value.is_none() {
                    p.devices.clipboard = Some(sign != '-');
                } else {
                    p.devices.clipboard = Some(true);
                    for part in val().split(',') {
                        if let Some(x) = part.strip_prefix("direction-to:") {
                            p.devices.clipboard_direction = match x {
                                "all" => Some(Direction::All),
                                "local" => Some(Direction::Local),
                                "remote" => Some(Direction::Remote),
                                "off" => Some(Direction::Off),
                                _ => None,
                            };
                        } else if let Some(x) = part.strip_prefix("files-to:") {
                            p.devices.clipboard_files = match x {
                                "all" => Some(Direction::All),
                                "local" => Some(Direction::Local),
                                "remote" => Some(Direction::Remote),
                                "off" => Some(Direction::Off),
                                _ => None,
                            };
                        }
                    }
                }
            }
            "audio-mode" => {
                p.devices.audio_mode = match value.as_deref() {
                    Some("none") | Some("0") => Some(AudioMode::None),
                    Some("redirect") | Some("1") => Some(AudioMode::Redirect),
                    Some("server") | Some("2") => Some(AudioMode::Server),
                    _ => None,
                }
            }
            "sound" => {
                p.devices.sound = true;
                if let Some(v) = &value {
                    for part in v.split(',') {
                        if let Some(x) = part.strip_prefix("sys:") {
                            p.devices.sound_opts.sys = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("dev:") {
                            p.devices.sound_opts.dev = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("latency:") {
                            p.devices.sound_opts.latency = x.parse().ok();
                        } else if let Some(x) = part.strip_prefix("quality:") {
                            p.devices.sound_opts.quality = x.parse().ok();
                        }
                    }
                }
            }
            "microphone" => {
                p.devices.microphone = true;
                if let Some(v) = &value {
                    for part in v.split(',') {
                        if let Some(x) = part.strip_prefix("sys:") {
                            p.devices.mic_opts.sys = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("dev:") {
                            p.devices.mic_opts.dev = Some(x.into());
                        }
                    }
                }
            }
            "drive" => {
                if let Some(v) = &value {
                    if let Some((name, path)) = v.split_once(',') {
                        p.devices.drives.push(DriveShare {
                            name: name.to_string(),
                            path: path.to_string(),
                        });
                    }
                }
            }
            "drives" => p.devices.all_drives = sign != '-',
            "home-drive" => p.devices.home_drive = sign != '-',
            "printer" => {
                p.devices.printer = true;
                if let Some(v) = value {
                    let parts: Vec<&str> = v.split(',').collect();
                    p.devices.printer_name = parts.first().map(|s| s.to_string());
                    p.devices.printer_driver = parts.get(1).map(|s| s.to_string());
                    p.devices.printer_default = parts.contains(&"default");
                }
            }
            "serial" => {
                let mut s = SerialOpts::default();
                if let Some(v) = value {
                    let parts: Vec<&str> = v.split(',').collect();
                    s.name = parts.first().map(|s| s.to_string());
                    s.path = parts.get(1).map(|s| s.to_string());
                    s.driver = parts.get(2).filter(|d| **d != "permissive").map(|s| s.to_string());
                    s.permissive = parts.contains(&"permissive");
                }
                p.devices.serial = Some(s);
            }
            "parallel" => {
                let mut s = ParallelOpts::default();
                if let Some(v) = value {
                    let parts: Vec<&str> = v.split(',').collect();
                    s.name = parts.first().map(|s| s.to_string());
                    s.path = parts.get(1).map(|s| s.to_string());
                }
                p.devices.parallel = Some(s);
            }
            "smartcard" => {
                p.devices.smartcard_enabled = true;
                p.devices.smartcard = value;
            }
            "usb" => {
                let mut u = UsbOpts::default();
                if let Some(v) = value {
                    for part in v.split(',') {
                        if part == "auto" {
                            u.auto_redirect = true;
                        } else if part == "dbg" {
                            u.debug = true;
                        } else if let Some(x) = part.strip_prefix("id:") {
                            u.ids = Some(x.to_string());
                        } else if let Some(x) = part.strip_prefix("addr:") {
                            u.addrs = Some(x.to_string());
                        }
                    }
                }
                p.devices.usb = Some(u);
            }
            "ssh-agent" => p.devices.ssh_agent = sign != '-',

            // ---- Сеть и безопасность ----
            "sec" => {
                p.network.security_protocol = match value.as_deref() {
                    Some("rdp") => Some(SecurityProtocol::Rdp),
                    Some("tls") => Some(SecurityProtocol::Tls),
                    Some("nla") => Some(SecurityProtocol::Nla),
                    Some("ext") => Some(SecurityProtocol::Ext),
                    Some("aad") => Some(SecurityProtocol::Aad),
                    _ => Some(SecurityProtocol::Negotiate),
                }
            }
            "gateway" | "g" => {
                let mut gw = GatewayOpts::default();
                if let Some(v) = value {
                    for (i, part) in v.split(',').enumerate() {
                        if i == 0 {
                            // Современный синтаксис начинается с «g:», устаревший — сразу с адреса.
                            let part = part.strip_prefix("g:").unwrap_or(part);
                            if let Some((h, port)) = part.rsplit_once(':') {
                                if !h.is_empty() && port.parse::<u16>().is_ok() {
                                    gw.host = h.to_string();
                                    gw.port = port.parse().ok();
                                    continue;
                                }
                            }
                            gw.host = part.to_string();
                        } else if let Some(x) = part.strip_prefix("u:") {
                            gw.username = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("d:") {
                            gw.domain = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("p:") {
                            gw.password = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("usage-method:") {
                            gw.usage_method = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("type:") {
                            gw.gw_type = Some(x.into());
                        }
                    }
                }
                p.network.gateway = Some(gw);
            }
            "gu" | "gd" | "gp" => {
                // Устаревший синтаксис шлюза: /g:host /gu:user /gd:dom /gp:pass
                let gw = p.network.gateway.get_or_insert_with(GatewayOpts::default);
                match key {
                    "gu" => gw.username = value,
                    "gd" => gw.domain = value,
                    "gp" => gw.password = value,
                    _ => {}
                }
            }
            "proxy" => p.network.proxy = value,
            "cert" => {
                if let Some(v) = &value {
                    for part in v.split(',') {
                        match part {
                            "tofu" => p.network.cert_policy = CertPolicy::Tofu,
                            "ignore" => p.network.cert_policy = CertPolicy::Ignore,
                            "deny" => p.network.cert_policy = CertPolicy::Deny,
                            s if s.starts_with("name:") => {
                                p.network.cert_policy = CertPolicy::Name;
                                p.network.cert_name = Some(s[5..].to_string());
                            }
                            s if s.starts_with("fingerprint:") => {
                                p.network.cert_fingerprint = Some(s[12..].to_string());
                            }
                            _ => {}
                        }
                    }
                }
            }
            "tls" => {
                if let Some(v) = &value {
                    for part in v.split(',') {
                        if let Some(x) = part.strip_prefix("seclevel:") {
                            p.network.tls_seclevel = x.parse().ok();
                        } else if let Some(x) = part.strip_prefix("enforce:") {
                            p.network.tls_enforce = match x {
                                "ssl3" => Some(TlsEnforce::Ssl3),
                                "1.0" => Some(TlsEnforce::V1_0),
                                "1.1" => Some(TlsEnforce::V1_1),
                                "1.2" => Some(TlsEnforce::V1_2),
                                "1.3" => Some(TlsEnforce::V1_3),
                                _ => None,
                            };
                        }
                    }
                }
            }
            "auto-reconnect" => p.network.auto_reconnect = sign != '-',
            "auto-reconnect-max-retries" => {
                p.network.auto_reconnect_max_retries = num.map(|n| n as u32)
            }
            "restricted-admin" => p.network.restricted_admin = sign != '-',
            "pth" => {
                p.network.pth = value;
            }
            "ipv4" => {
                p.network.ip_preference = if value.as_deref() == Some("force") {
                    IpPreference::Ipv4Force
                } else {
                    IpPreference::Ipv4
                }
            }
            "ipv6" => {
                p.network.ip_preference = if value.as_deref() == Some("force") {
                    IpPreference::Ipv6Force
                } else {
                    IpPreference::Ipv6
                }
            }

            // ---- RemoteApp / оболочка ----
            "app" => {
                p.remote_app.enabled = true;
                if let Some(v) = &value {
                    for part in v.split(',') {
                        if let Some(x) = part.strip_prefix("program:") {
                            p.remote_app.program = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("cmd:") {
                            p.remote_app.cmd = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("file:") {
                            p.remote_app.file = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("guid:") {
                            p.remote_app.guid = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("icon:") {
                            p.remote_app.icon = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("name:") {
                            p.remote_app.name = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("workdir:") {
                            p.remote_app.workdir = Some(x.into());
                        } else if let Some(x) = part.strip_prefix("hidef:") {
                            p.remote_app.hidef = Some(x == "on");
                        }
                    }
                }
            }
            "shell" => p.remote_app.shell = value,
            "shell-dir" => p.remote_app.shell_dir = value,

            // ---- Прочее ----
            "client-hostname" => p.misc.client_hostname = value,
            "client-build-number" => p.misc.client_build = num.map(|n| n as u32),
            "load-balance-info" => p.misc.load_balance_info = value,
            "log-level" => p.misc.log_level = value,

            // ---- Неизвестное — в дополнительные аргументы ----
            _ => unknown.push(tok),
        }
    }

    if p.host.is_empty() {
        return Err("В командной строке не найден адрес сервера (/v:)".into());
    }
    if p.name.is_empty() {
        p.name = p.host.clone();
    }
    // Нераспознанные аргументы сохраняются в extra_args, чтобы импорт
    // не терял функциональность исходной команды.
    p.extra_args = unknown.clone();
    Ok(ImportResult { profile: p, unknown })
}

// ---------------------------------------------------------------------------
// Вспомогательные функции
// ---------------------------------------------------------------------------

fn nonempty(s: &Option<String>) -> Option<String> {
    s.as_ref().filter(|s| !s.trim().is_empty()).cloned()
}

/// Трёхпозиционный переключатель.
fn tri(v: Option<bool>) -> Option<bool> {
    v
}

/// `+флаг` / `-флаг` для `Option<bool>`.
fn tri_flag(a: &mut Vec<String>, v: Option<bool>, name: &str) {
    match v {
        Some(true) => a.push(format!("+{name}")),
        Some(false) => a.push(format!("-{name}")),
        None => {}
    }
}

fn on_off(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

fn direction_str(d: Direction) -> &'static str {
    match d {
        Direction::All => "all",
        Direction::Local => "local",
        Direction::Remote => "remote",
        Direction::Off => "off",
    }
}

fn network_str(n: NetworkType) -> &'static str {
    match n {
        NetworkType::Invalid => "invalid",
        NetworkType::Modem => "modem",
        NetworkType::Broadband => "broadband",
        NetworkType::BroadbandLow => "broadband-low",
        NetworkType::BroadbandHigh => "broadband-high",
        NetworkType::Wan => "wan",
        NetworkType::Lan => "lan",
        NetworkType::Auto => "auto",
    }
}

// ---------------------------------------------------------------------------
// Тесты
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_profile() {
        let mut p = SessionProfile::default();
        p.host = "192.168.1.10".into();
        let args = build_args(&p, None);
        assert_eq!(args, vec!["/v:192.168.1.10"]);
    }

    #[test]
    fn new_profile_defaults() {
        let p = SessionProfile::new("test");
        let args = build_args(&p, None);
        assert!(args.contains(&"+dynamic-resolution".to_string()));
        assert!(args.contains(&"/cert:tofu".to_string()));
        assert!(args.contains(&"+auto-reconnect".to_string()));
        // Пустой адрес — не должно быть /v:
        assert!(!args.iter().any(|a| a.starts_with("/v:")));
    }

    #[test]
    fn credentials_and_port() {
        let mut p = SessionProfile::default();
        p.host = "rdp.corp.io".into();
        p.port = Some(3390);
        p.username = Some("admin".into());
        p.domain = Some("CORP".into());
        let args = build_args(&p, Some("secret"));
        assert!(args.contains(&"/u:admin".to_string()));
        assert!(args.contains(&"/d:CORP".to_string()));
        assert!(args.contains(&"/p:secret".to_string()));
        assert!(args.contains(&"/v:rdp.corp.io".to_string()));
        assert!(args.contains(&"/port:3390".to_string()));
    }

    #[test]
    fn masked_password() {
        let mut p = SessionProfile::default();
        p.host = "h".into();
        p.network.gateway = Some(GatewayOpts {
            host: "gw.corp.io".into(),
            username: Some("gwuser".into()),
            password: Some("gwpass".into()),
            ..Default::default()
        });
        let args = build_args_masked(&p, Some("secret"), true);
        assert!(args.iter().any(|a| a == "/p:••••••••"));
        assert!(args.iter().any(|a| a.contains("p:••••••••") && a.starts_with("/gateway:")));
        // Реальные пароли не должны попасть в маскированный вывод.
        assert!(!args.iter().any(|a| a.contains("secret")));
        assert!(!args.iter().any(|a| a.contains("gwpass")));
    }

    #[test]
    fn display_modes() {
        let mut p = SessionProfile::default();
        p.host = "h".into();
        p.display.size_mode = SizeMode::Fixed;
        p.display.width = Some(1280);
        p.display.height = Some(720);
        p.display.fullscreen = true;
        p.display.bpp = Some(32);
        p.display.multimon = true;
        p.display.monitors = Some("0,1".into());
        let args = build_args(&p, None);
        assert!(args.contains(&"+f".to_string()));
        assert!(args.contains(&"/w:1280".to_string()));
        assert!(args.contains(&"/h:720".to_string()));
        assert!(args.contains(&"/bpp:32".to_string()));
        assert!(args.contains(&"+multimon".to_string()));
        assert!(args.contains(&"/monitors:0,1".to_string()));
    }

    #[test]
    fn smart_sizing_with_size() {
        let mut p = SessionProfile::default();
        p.host = "h".into();
        p.display.size_mode = SizeMode::SmartSizing;
        p.display.width = Some(800);
        p.display.height = Some(600);
        let args = build_args(&p, None);
        assert!(args.contains(&"/smart-sizing:800x600".to_string()));
    }

    #[test]
    fn devices_and_redirect() {
        let mut p = SessionProfile::default();
        p.host = "h".into();
        p.devices.drives = vec![
            DriveShare { name: "home".into(), path: "/home/user".into() },
            DriveShare { name: "media".into(), path: "/mnt/media".into() },
        ];
        p.devices.printer = true;
        p.devices.printer_name = Some("HP".into());
        p.devices.printer_driver = Some("MS Publisher Imagesetter".into());
        p.devices.sound = true;
        p.devices.sound_opts.sys = Some("pulse".into());
        p.devices.clipboard = Some(false);
        p.devices.usb = Some(UsbOpts {
            auto_redirect: true,
            ..Default::default()
        });
        let args = build_args(&p, None);
        assert!(args.contains(&"/drive:home,/home/user".to_string()));
        assert!(args.contains(&"/drive:media,/mnt/media".to_string()));
        assert!(args.contains(&"/printer:HP,MS Publisher Imagesetter".to_string()));
        assert!(args.contains(&"/sound:sys:pulse".to_string()));
        assert!(args.contains(&"-clipboard".to_string()));
        assert!(args.contains(&"/usb:auto".to_string()));
    }

    #[test]
    fn gateway_string() {
        let mut p = SessionProfile::default();
        p.host = "h".into();
        p.network.gateway = Some(GatewayOpts {
            host: "gw.corp.io".into(),
            port: Some(443),
            username: Some("u1".into()),
            domain: Some("D1".into()),
            password: Some("pw1".into()),
            usage_method: Some("direct".into()),
            gw_type: Some("http".into()),
            ..Default::default()
        });
        let args = build_args(&p, None);
        assert!(args.contains(&"/gateway:g:gw.corp.io:443,u:u1,d:D1,p:pw1,usage-method:direct,type:http".to_string()));
    }

    #[test]
    fn extra_args_passed_verbatim() {
        let mut p = SessionProfile::default();
        p.host = "h".into();
        p.extra_args = vec!["/vmconnect:UUID-123".into(), "+old-license".into()];
        let args = build_args(&p, None);
        assert!(args.contains(&"/vmconnect:UUID-123".to_string()));
        assert!(args.contains(&"+old-license".to_string()));
    }

    #[test]
    fn gfx_options() {
        let mut p = SessionProfile::default();
        p.host = "h".into();
        p.performance.gfx = true;
        p.performance.gfx_codec = Some(GfxCodec::Avc444);
        p.performance.gfx_thin_client = Some(false);
        let args = build_args(&p, None);
        assert!(args.contains(&"/gfx:AVC444,thin-client:off".to_string()));
    }

    // ---- Импорт ----

    #[test]
    fn import_full_command() {
        let cmd = r#"xfreerdp3 /u:CONTOSO\JohnDoe /p:pwd123 /v:rdp.contoso.com /size:1366x768 /bpp:32 +window-drag -wallpaper /drive:home,/home/john /sound:sys:pulse /sec:nla /cert:tofu"#;
        let res = parse_command(cmd).unwrap();
        let p = res.profile;
        assert_eq!(p.host, "rdp.contoso.com");
        assert_eq!(p.username, Some("JohnDoe".into()));
        assert_eq!(p.domain, Some("CONTOSO".into()));
        assert_eq!(p.password, Some("pwd123".into()));
        assert_eq!(p.display.size_mode, SizeMode::Fixed);
        assert_eq!(p.display.width, Some(1366));
        assert_eq!(p.display.height, Some(768));
        assert_eq!(p.display.bpp, Some(32));
        assert!(p.performance.window_drag);
        assert_eq!(p.performance.wallpaper, Some(false));
        assert_eq!(p.devices.drives.len(), 1);
        assert_eq!(p.devices.drives[0].name, "home");
        assert!(p.devices.sound);
        assert_eq!(p.devices.sound_opts.sys, Some("pulse".into()));
        assert_eq!(p.network.security_protocol, Some(SecurityProtocol::Nla));
        assert_eq!(p.network.cert_policy, CertPolicy::Tofu);
        assert!(res.unknown.is_empty());
    }

    #[test]
    fn import_host_with_port() {
        let res = parse_command("/v:192.168.1.100:4489").unwrap();
        assert_eq!(res.profile.host, "192.168.1.100");
        assert_eq!(res.profile.port, Some(4489));
    }

    #[test]
    fn import_user_at_domain() {
        let res = parse_command("/u:JohnDoe@CONTOSO /v:h").unwrap();
        assert_eq!(res.profile.username, Some("JohnDoe".into()));
        assert_eq!(res.profile.domain, Some("CONTOSO".into()));
    }

    #[test]
    fn import_unknown_goes_to_extra() {
        let res = parse_command("/v:h /vmconnect:ABC /tune:x:1 /rdp2tcp:/usr/bin/rdp2tcp").unwrap();
        assert!(res.profile.extra_args.contains(&"/vmconnect:ABC".to_string()));
        assert!(res.profile.extra_args.contains(&"/tune:x:1".to_string()));
        assert!(res.profile.extra_args.contains(&"/rdp2tcp:/usr/bin/rdp2tcp".to_string()));
    }

    #[test]
    fn import_requires_host() {
        assert!(parse_command("/u:user").is_err());
    }

    #[test]
    fn import_gateway() {
        let res = parse_command("/gateway:g:gw.io:443,u:gu,d:GD,p:gp,type:http /v:h").unwrap();
        let gw = res.profile.network.gateway.unwrap();
        assert_eq!(gw.host, "gw.io");
        assert_eq!(gw.port, Some(443));
        assert_eq!(gw.username, Some("gu".into()));
        assert_eq!(gw.domain, Some("GD".into()));
        assert_eq!(gw.password, Some("gp".into()));
        assert_eq!(gw.gw_type, Some("http".into()));
    }

    #[test]
    fn import_legacy_gateway() {
        let res = parse_command("/g:gw.io:443 /gu:gu /gd:GD /gp:gp /v:h").unwrap();
        let gw = res.profile.network.gateway.unwrap();
        assert_eq!(gw.host, "gw.io");
        assert_eq!(gw.port, Some(443));
        assert_eq!(gw.username, Some("gu".into()));
        assert_eq!(gw.domain, Some("GD".into()));
        assert_eq!(gw.password, Some("gp".into()));
    }

    #[test]
    fn tokenize_keeps_backslash() {
        // DOMAIN\user не должен превращаться в DOMAINuser
        let tokens = tokenize(r#"/u:CONTOSO\John "/drive:share,/home/my dir""#).unwrap();
        assert_eq!(tokens[0], r"/u:CONTOSO\John");
        assert_eq!(tokens[1], "/drive:share,/home/my dir");
    }

    #[test]
    fn import_roundtrip() {
        // Команда, собранная из профиля, должна разбираться обратно
        // в эквивалентный профиль.
        let mut p = SessionProfile::new("rt");
        p.host = "rt.host.io".into();
        p.port = Some(3390);
        p.username = Some("user".into());
        p.display.fullscreen = true;
        p.display.multimon = true;
        p.devices.sound = true;
        p.devices.clipboard = Some(false);
        p.network.security_protocol = Some(SecurityProtocol::Nla);
        p.performance.rfx = true;

        let args = build_args(&p, None);
        let cmdline = format!("xfreerdp3 {}", args.join(" "));
        let res = parse_command(&cmdline).unwrap();
        let q = res.profile;
        assert_eq!(q.host, p.host);
        assert_eq!(q.port, p.port);
        assert_eq!(q.username, p.username);
        assert!(q.display.fullscreen);
        assert!(q.display.multimon);
        assert!(q.devices.sound);
        assert_eq!(q.devices.clipboard, Some(false));
        assert_eq!(q.network.security_protocol, Some(SecurityProtocol::Nla));
        assert!(q.performance.rfx);
        assert!(res.unknown.is_empty());
    }
}

//! Standalone test fixture, compiled by the integration test (never a shipped binary target).
#![allow(dead_code)]
use ag_settings::{ConfigError, Result};
#[allow(unsafe_code)]
#[path = "../../src/win32.rs"]
mod win32;
use serde_json::{Value,json};
use std::{fs, io::{Read,Write}, net::{TcpListener,TcpStream}, path::{Path,PathBuf}, thread, time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
fn argument<'a>(args:&'a [String],flag:&str)->Option<&'a str> { args.iter().position(|s|s==flag).and_then(|i|args.get(i+1)).map(String::as_str) }
fn read(path:&Path)->Value { fs::read(path).ok().and_then(|b|serde_json::from_slice(&b).ok()).unwrap_or(Value::Null) }
fn write(path:&Path,value:Value) { ag_settings::atomic_write(path,value.to_string().as_bytes()).expect("fixture write"); }
fn done(root:&Path)->bool { root.join("fixture.shutdown").exists() }
fn serve(mut stream:TcpStream,root:&Path,body:&Value,token:Option<&str>) {
    let _=stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut input=[0u8;8192]; let Ok(n)=stream.read(&mut input) else {return};
    if let Some(token)=token {
        if !String::from_utf8_lossy(&input[..n]).contains(&format!("Authorization: Bearer {token}\r\n")) {return;}
        let _=fs::write(root.join("fixture-auth-ok"),"ok");
    }
    let body=body.to_string(); let reply=format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
    let _=stream.write_all(reply.as_bytes());
}
fn http_thread(listener:TcpListener,root:PathBuf,body:Value,token:Option<String>) {
    listener.set_nonblocking(true).expect("nonblocking");
    thread::spawn(move || { let deadline=Instant::now()+Duration::from_secs(120); while !done(&root) && Instant::now()<deadline {
        if let Ok((stream,_))=listener.accept() {serve(stream,&root,&body,token.as_deref());} else {thread::sleep(Duration::from_millis(5));}
    }});
}
fn heartbeat()->String {
    let ms=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    let days=ms/86400000; let rem=ms%86400000;
    let z=days+719468; let era=z/146097; let doe=z-era*146097; let yoe=(doe-doe/1460+doe/36524-doe/146096)/365;
    let mut year=yoe+era*400; let doy=doe-(365*yoe+yoe/4-yoe/100); let mp=(5*doy+2)/153;
    let day=doy-(153*mp+2)/5+1; let month=mp+if mp<10 {3}else{-9}; year+=i64::from(month<=2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",rem/3600000,(rem/60000)%60,(rem/1000)%60,rem%1000)
}
fn run()->Result<()> {
    let exe=std::env::current_exe().expect("exe");
    let root=exe.ancestors().find(|p|p.join(".fixture-root").is_file()).expect("isolated fixture root").to_path_buf();
    let process=win32::process(std::process::id()).expect("native identity");
    write(&root.join(format!("fixture-process-{}.json",process.pid)),json!({"pid":process.pid,"exe":process.exe,"creation_ticks":process.creation_ticks.to_string()}));
    let args:Vec<_>=std::env::args().collect();
    let name=exe.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
    if args.iter().any(|arg| arg == "--identity-hold") {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !done(&root) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        return Ok(());
    }
    match name.as_str() {
        "mihomo.exe" => {
            thread::sleep(Duration::from_millis(60));
            if args.iter().any(|s|s=="-t") {return Ok(());}
            if root.join("fixture-no-listeners").exists() {
                write(&root.join("fixture-unready-core.json"), json!({"pid":process.pid}));
                let deadline=Instant::now()+Duration::from_secs(120);
                while !done(&root) && Instant::now()<deadline {thread::sleep(Duration::from_millis(10));}
                return Ok(());
            }
            let config=read(Path::new(argument(&args,"-f").expect("config")));
            let proxy=config["proxy-groups"][0]["proxies"][0].as_str().unwrap_or("FIRST");
            if root.join("fixture-fail-second").exists() && proxy=="SECOND" {return Err(ConfigError::new("FIXTURE_FAIL","fixture","simulated start failure"));}
            let mut listeners=Vec::new();
            for row in config["listeners"].as_array().expect("listeners") { listeners.push(TcpListener::bind(("127.0.0.1",row["port"].as_u64().unwrap() as u16)).expect("proxy port")); }
            let control=argument(&args,"-ext-ctl").expect("controller");
            let listener=TcpListener::bind(control).expect("controller port");
            http_thread(listener,root.clone(),json!({"proxies":{"PROXY":{"now":proxy}}}),argument(&args,"-secret").map(str::to_owned));
            let deadline=Instant::now()+Duration::from_secs(120); while !done(&root) && Instant::now()<deadline {thread::sleep(Duration::from_millis(10));}
            drop(listeners);
        }
        "antigravity.exe" => {
            let listener=TcpListener::bind(("127.0.0.1",0)).expect("app port"); let port=listener.local_addr().unwrap().port();
            http_thread(listener,root.clone(),json!({"webSocketDebuggerUrl":format!("ws://127.0.0.1:{port}/devtools/browser/fixture-utf8")}),None);
            win32::fixture_window(&root,true)?;
        }
        "firefox.exe" => {
            let profile=Path::new(argument(&args,"-profile").expect("profile"));
            fs::write(profile.join("fixture-opened"),"synthetic account retained").expect("profile marker");
            win32::fixture_window(&root,false)?;
        }
        "node.exe" => {
            if args.iter().any(|s|s=="--close") { if !root.join("fixture-ignore-app-close").exists() { fs::write(root.join("fixture-close-app"),"close").unwrap(); } thread::sleep(Duration::from_millis(60)); return Ok(()); }
            let settings=read(Path::new(argument(&args,"--settings").expect("settings")));
            let state=Path::new(settings["settings"]["paths"]["state"].as_str().unwrap());
            let deadline=Instant::now()+Duration::from_secs(120);
            while !done(&root) && !state.join("langpack.stop").exists() && Instant::now()<deadline {
                let target=read(&state.join("langpack-target.json"));
                write(&state.join("langpack-status.json"),json!({"pid":process.pid,"app_pid":target["pid"],"heartbeat":heartbeat(),"attached_targets":1,"error":""}));
                thread::sleep(Duration::from_millis(30));
            }
        }
        _=>return Err(ConfigError::new("FIXTURE_ROLE","fixture","unknown fixture role")),
    }
    Ok(())
}
fn main() { if run().is_err() {std::process::exit(2);} }

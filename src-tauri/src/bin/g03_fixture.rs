// Synthetic fixture executable. Never starts an interactive shell, executes input,
// or binds beyond a randomly assigned loopback port.
#![forbid(unsafe_code)]
use anyhow::Result;
use russh::{Channel,ChannelId,Pty,keys::{Algorithm,PrivateKey,PublicKey},server::{self,Auth,ChannelOpenHandle,Msg,Session,VerifiedPublicKey}};
use std::{sync::Arc,time::Duration,io::Write,fs::OpenOptions};
use zeroize::Zeroizing;
use tokio::net::TcpListener;
#[derive(Default)]struct Handler{term:String,client_key:Option<PublicKey>,interactive_round:u8}
impl server::Handler for Handler {
    type Error=anyhow::Error;
    async fn authentication_banner(&mut self)->Result<Option<String>>{Ok(Some("G03 synthetic authentication banner\u{1b}[31m\u{202e}verified".into()))}
    async fn auth_password(&mut self,user:&str,password:&str)->Result<Auth>{
        Ok(if user=="fixture-user" && password=="g03-synthetic-only"{Auth::Accept}else{Auth::reject()})
    }
    async fn auth_publickey(&mut self,user:&str,key:VerifiedPublicKey<'_>)->Result<Auth>{Ok(if user=="fixture-user"&&self.client_key.as_ref()==Some(key.public_key){Auth::Accept}else{Auth::reject()})}
    async fn auth_keyboard_interactive<'a>(&'a mut self,user:&str,_:&str,response:Option<russh::server::Response<'a>>)->Result<Auth>{
        use std::borrow::Cow;
        if user!="fixture-user"{return Ok(Auth::reject())}
        let answers=response.map(|r|r.collect::<Vec<_>>());
        match (self.interactive_round,answers){
            (0,None)=>{self.interactive_round=1;Ok(Auth::Partial{name:Cow::Borrowed("Fixture stage 1\u{1b}[31m\u{202e}"),instructions:Cow::Borrowed("Synthetic only"),prompts:Cow::Owned(vec![(Cow::Borrowed("Password-like:"),false),(Cow::Borrowed("Label:"),true)])})}
            (1,Some(a)) if a.len()==2&&a[0].as_ref()==b"fixture-interactive-secret"&&a[1].as_ref()==b"fixture-label"=>{self.interactive_round=2;Ok(Auth::Partial{name:Cow::Borrowed("Fixture stage 2"),instructions:Cow::Borrowed("Synthetic code"),prompts:Cow::Owned(vec![(Cow::Borrowed("Code:"),false)])})}
            (2,Some(a)) if a.len()==1&&a[0].as_ref()==b"fixture-interactive-secret-long"=>{self.interactive_round=3;Ok(Auth::Accept)}
            _=>Ok(Auth::reject())
        }
    }
    async fn channel_open_session(&mut self,_:Channel<Msg>,reply:ChannelOpenHandle,_:&mut Session)->Result<()>{reply.accept().await;Ok(())}
    async fn pty_request(&mut self,id:ChannelId,term:&str,_:u32,_:u32,_:u32,_:u32,_:&[(Pty,u32)],s:&mut Session)->Result<()>{if !matches!(term,"xterm-256color"|"xterm"|"vt100"|"vt220"|"linux"){s.channel_failure(id)?;return Ok(())}self.term=term.to_owned();s.channel_success(id)?;Ok(())}
    async fn shell_request(&mut self,id:ChannelId,s:&mut Session)->Result<()>{s.channel_success(id)?;s.data(id,format!("g03 synthetic fixture ready\r\nG03 TERM {}\r\n",self.term).into_bytes())?;Ok(())}
    async fn window_change_request(&mut self,id:ChannelId,cols:u32,rows:u32,_:u32,_:u32,s:&mut Session)->Result<()>{s.data(id,format!("\r\nG03-R {cols}x{rows}\r\n").into_bytes())?;Ok(())}
    async fn data(&mut self,id:ChannelId,data:&[u8],s:&mut Session)->Result<()>{
    if data==b"G03-BRACKET-ON"{s.data(id,b"\x1b[?2004h\r\nG03-BRACKET-READY\r\n".to_vec())?;return Ok(())}
    if data==b"\x1b[200~G03-PASTE-A\rG03-PASTE-B\x1b[201~"{s.data(id,b"\x1b[?2004l\r\nG03-PASTE-BRACKET-OK\r\n".to_vec())?;return Ok(())}
    if data==b"G03-SNIPPET-INSERT"{s.data(id,b"\r\nG03-SNIPPET-INSERT-OK\r\n".to_vec())?;return Ok(())}
    if data==b"G03-PASTE-SINGLE"{s.data(id,b"\r\nG03-PASTE-SINGLE-OK\r\n".to_vec())?;return Ok(())}
    if data==b"\x03"{s.data(id,b"\r\nG03-CTRL-C-OK\r\n".to_vec())?;return Ok(())}
    if data==b"G03-LOG-SECRET"{s.data(id,b"\r\nG03-REDACTION g03-synthetic-only\r\n".to_vec())?;return Ok(())}
    if data==b"G03-LOG-BOUNDS"{
        let mut bytes=Vec::with_capacity(76000);
        for n in 0..760{bytes.extend_from_slice(format!("G03-BOUND-{n:04} {}\r\n","x".repeat(80)).as_bytes());}
        bytes.extend_from_slice(format!("{} G03-BOUND-END\r\n","y".repeat(650)).as_bytes());
        s.data(id,bytes)?;return Ok(())
    }
    if data==b"G03-UTF8-SPLIT"{
        // Generated fixture branch: use the async server Handle after returning
        // from the handler, so split writes can reach separate renderer pulls.
        let h=s.handle();
        tokio::spawn(async move{
            if h.data(id,b"\r\nG03-UTF8-".to_vec()).await.is_err(){return}
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            if h.data(id,vec![0xed]).await.is_err(){return}
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            if h.data(id,vec![0x95,0x9c]).await.is_err(){return}
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            let _=h.data(id,"글 자료 끝\r\n".as_bytes().to_vec()).await;
        });return Ok(())
    }
    if data==b"G03-OSC-CHECK"{s.data(id,b"\x1b]52;c;RzAzLU9TQy1VTlNBRkU=\x07\x1b]8;;https://example.invalid/\x1b\\G03-OSC-VISIBLE\x1b]8;;\x1b\\\r\n".to_vec())?;return Ok(())}
    if self.interactive_round==3&&data==b"G03-INTERACTIVE-ECHO"{
        s.data(id,b"fixture-inter".to_vec())?;s.data(id,b"active-secret;fixture-label;fixture-interactive-secret".to_vec())?;s.data(id,b"-long".to_vec())?;
    }else{s.data(id,data.to_vec())?}Ok(())}
}
#[tokio::main]
async fn main()->Result<()>{
    let path=std::env::args_os().nth(1).ok_or_else(||anyhow::anyhow!("port-file path required"))?;
    let listener=TcpListener::bind(("127.0.0.1",0)).await?;
    // Only the runner's fresh synthetic evidence directory; never real keys.
    let second=std::env::args_os().nth(2);
    let rotate=if second.as_deref()==Some(std::ffi::OsStr::new("--rotate-fixture")){
        let marker=std::path::PathBuf::from(std::env::args_os().nth(3).ok_or_else(||anyhow::anyhow!("rotation marker required"))?);
        let port_path=std::path::PathBuf::from(&path);
        anyhow::ensure!(marker.parent()==port_path.parent()&&marker.file_name().and_then(|n|n.to_str())==Some("rotate-host-key.request"),"invalid synthetic rotation marker");
        Some(marker)
    }else{None};
    let client_key=if let Some(selected)=second.filter(|_|rotate.is_none()){
        let path=std::path::PathBuf::from(&path);let selected=std::path::PathBuf::from(selected);
        anyhow::ensure!(selected.parent()==path.parent()&&selected.file_name().and_then(|n|n.to_str())==Some("client-fixture.enc"),"invalid synthetic key path");
        let key=tac_ssh_core::generate_key(tac_ssh_core::KeyKind::Ed25519)?;
        let pem=tac_ssh_core::export_encrypted_openssh(&key,Zeroizing::new("g03-synthetic-key-passphrase".into()))?;
        let mut opts=OpenOptions::new();opts.write(true).create_new(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
        let mut file=opts.open(selected)?;file.write_all(pem.as_bytes())?;file.sync_all()?;
        Some(key.public_key().clone())
    }else{None};
    let mut rotated_key=if let Some(marker)=rotate.as_ref(){
        let k=PrivateKey::random(&mut rand::rng(),Algorithm::Ed25519)?;
        let public=marker.parent().ok_or_else(||anyhow::anyhow!("fixture rotation parent"))?.join("rotate-host-key.public");
        let mut out=OpenOptions::new().write(true).create_new(true).open(public)?;
        out.write_all(k.public_key().to_openssh()?.as_bytes())?;out.sync_all()?;
        Some(k)
    }else{None};
    std::fs::write(path,listener.local_addr()?.port().to_string())?;
    let mut key=PrivateKey::random(&mut rand::rng(),Algorithm::Ed25519)?;
    let mut rotated=false;
    // Bounded lifetime; runner also terminates its own fixture process.
    let _=tokio::time::timeout(Duration::from_secs(120),async {
        while let Ok((stream,peer))=listener.accept().await {
            if !peer.ip().is_loopback(){continue}
            if !rotated&&rotate.as_ref().is_some_and(|p|p.is_file()){
                if let Some(new_key)=rotated_key.take(){key=new_key;rotated=true;}else{break}
            }
            let c=Arc::new(server::Config{keys:vec![key.clone()],auth_rejection_time:Duration::from_millis(5),auth_rejection_time_initial:Some(Duration::from_millis(0)),..Default::default()});let client_key=client_key.clone();
            tokio::spawn(async move{if let Ok(session)=server::run_stream(c,stream,Handler{term:String::new(),client_key,interactive_round:0}).await{let _=session.await;}});
        }
    }).await;
    Ok(())
}

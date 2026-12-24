use serde::Serialize;
use tac_ssh_core::{KeyboardAuth,PromptRequest,auth::MAX_AUTH_BYTES};
use tokio::sync::mpsc;
use uuid::Uuid;
use zeroize::Zeroizing;

/// One receiver and one pending round; no answer is stored or reused.
pub struct KeyboardUi{
    rx:mpsc::Receiver<PromptRequest>,
    pending:Option<(Uuid,PromptRequest)>,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct PromptView{id:String,name:String,instructions:String,round:usize,prompts:Vec<PromptLine>}
#[derive(Serialize)]
pub struct PromptLine{text:String,echo:bool}
fn sanitized(s:&str)->String{
    s.chars().filter(|c|(!c.is_control()||matches!(*c,'\n'|'\t'))&&!matches!(*c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).collect()
}
fn answers_valid(answers:&[Zeroizing<String>],count:usize)->bool{
    answers.len()==count&&answers.iter().all(|a|a.len()<=4096)&&answers.iter().try_fold(0usize,|n,a|n.checked_add(a.len())).is_some_and(|n|n<=MAX_AUTH_BYTES)
}
impl KeyboardUi{
    pub fn channel()->(KeyboardAuth,Self){let (auth,rx)=KeyboardAuth::channel();(auth,Self{rx,pending:None})}
    pub fn poll(&mut self)->Option<PromptView>{
        if self.pending.is_none(){if let Ok(req)=self.rx.try_recv(){self.pending=Some((Uuid::new_v4(),req))}}
        let (id,round)=self.pending.as_ref()?;
        Some(PromptView{id:id.to_string(),name:sanitized(&round.name),instructions:sanitized(&round.instructions),round:round.round,
            prompts:round.prompts.iter().map(|p|PromptLine{text:sanitized(&p.text),echo:p.echo}).collect()})
    }
    pub fn answer(&mut self,id:Uuid,answers:Vec<Zeroizing<String>>)->Result<(),String>{
        let (expected,prompt)=self.pending.as_ref().ok_or("no pending authentication round")?;
        if *expected!=id{return Err("stale authentication round".into())}
        if !answers_valid(&answers,prompt.prompts.len()){return Err("invalid authentication response count or size".into())}
        let (_,req)=self.pending.take().ok_or("no pending authentication round")?;
        req.answer(answers).map_err(|_|"authentication round closed".into())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn prompt_sanitization_and_response_bounds(){
        assert_eq!(sanitized("A\u{1b}[31m\u{202e}B\nC"),"A[31mB\nC");
        assert!(answers_valid(&[Zeroizing::new("".into()),Zeroizing::new("ok".into())],2));
        assert!(!answers_valid(&[Zeroizing::new("x".repeat(4097))],1));
        assert!(!answers_valid(&[Zeroizing::new("x".into())],2));
        assert!(!answers_valid(&(0..5).map(|_|Zeroizing::new("x".repeat(4096))).collect::<Vec<_>>(),5));
    }
}
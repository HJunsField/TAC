//! Protected historical log adapter: original generated v1 plus new-only application v2.
//! owner DACL, fixed bounded receipt/catalogue, no enumeration, deletion or arbitrary paths.
use super::*;
const RECEIPT:&str="closed-receipt-v1.bin";
const CATALOG:&str="closed-catalog-v1.bin";
const RMAGIC:&[u8;8]=b"TACCLR1\0";
const CMAGIC:&[u8;8]=b"TACCAT1\0";
const APP_RECEIPT:&str="closed-receipt-v2.bin";
const APP_CATALOG:&str="closed-catalog-v2.bin";
const APP_RMAGIC:&[u8;8]=b"TACCLR2\0";
const APP_CMAGIC:&[u8;8]=b"TACCAT2\0";
#[derive(Clone,Copy,PartialEq,Eq)]enum Format{GeneratedV1,ApplicationV2}
impl Format{
 fn receipt(self)->&'static str{match self{Self::GeneratedV1=>RECEIPT,Self::ApplicationV2=>APP_RECEIPT}}
 fn catalog(self)->&'static str{match self{Self::GeneratedV1=>CATALOG,Self::ApplicationV2=>APP_CATALOG}}
 fn rmagic(self)->&'static [u8;8]{match self{Self::GeneratedV1=>RMAGIC,Self::ApplicationV2=>APP_RMAGIC}}
 fn cmagic(self)->&'static [u8;8]{match self{Self::GeneratedV1=>CMAGIC,Self::ApplicationV2=>APP_CMAGIC}}
}
const CATALOG_CAP:usize=1024;
const MAX_TAIL:usize=64*1024;
const TOTAL_LIMIT:u64=256*1024*1024;
const RHEAD:usize=8+16+24+24+4;
const RENTRY:usize=80;
const CROW:usize=16+8+4+32+32;
const RCAP:usize=RHEAD+MAX_SEGMENTS*RENTRY+32;
const CCAP:usize=8+CATALOG_CAP*CROW;
#[derive(Clone,Debug,PartialEq,Eq)] pub struct ClosedLog{pub session:Uuid,pub segments:u32,pub bytes:u64}
#[derive(Clone,PartialEq,Eq)]struct Row{meta:ClosedLog,receipt_hash:[u8;32]}
#[derive(Clone,Copy)]struct VerifiedSegment{entry:Entry,digest:[u8;32]}
#[derive(Debug,PartialEq,Eq)] pub struct HistoricalTail{pub bytes:Vec<u8>,pub total:u64,pub truncated:bool}
fn digest(b:&[u8])->[u8;32]{Sha256::digest(b).into()}
fn put_object(b:&mut Vec<u8>,id:Identity){b.extend_from_slice(&id.volume.to_le_bytes());b.extend_from_slice(&id.id)}
fn put_identity(b:&mut Vec<u8>,id:Identity){put_object(b,id);b.extend_from_slice(&id.size.to_le_bytes());b.extend_from_slice(&id.last_write.to_le_bytes());b.extend_from_slice(&id.change.to_le_bytes())}
struct Cursor<'a>{bytes:&'a[u8],offset:usize}
impl<'a> Cursor<'a>{
 fn take<const N:usize>(&mut self)->Result<[u8;N]>{let end=self.offset.checked_add(N).ok_or(Fault::Integrity)?;let b=self.bytes.get(self.offset..end).ok_or(Fault::Integrity)?.try_into().map_err(|_|Fault::Integrity)?;self.offset=end;Ok(b)}
 fn u64(&mut self)->Result<u64>{Ok(u64::from_le_bytes(self.take()?))}
 fn u32(&mut self)->Result<u32>{Ok(u32::from_le_bytes(self.take()?))}
 fn uuid(&mut self)->Result<Uuid>{Ok(Uuid::from_bytes(self.take()?))}
 fn object_matches(&mut self,id:Identity)->Result<bool>{Ok(self.u64()?==id.volume&&self.take::<16>()?==id.id)}
 fn identity(&mut self)->Result<Identity>{Ok(Identity{volume:self.u64()?,id:self.take()?,size:self.u64()?,last_write:i64::from_le_bytes(self.take()?),change:i64::from_le_bytes(self.take()?)})}
}
fn open_file(dir:HANDLE,n:&str,sid:&OwnerSid,write:bool)->Result<File>{
 let mut w=leaf(n)?;let access=FILE_READ_DATA|FILE_READ_ATTRIBUTES|READ_CONTROL|SYNCHRONIZE|if write{FILE_WRITE_DATA}else{0};
 let h=native(&mut w,dir,access,if write{0}else{FILE_SHARE_READ},FILE_OPEN,FILE_NON_DIRECTORY_FILE|FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
 identity(raw(&h),false)?;ntfs(raw(&h))?;sid.verify(raw(&h))?;Ok(File::from(h))
}
fn read_bounded(file:&mut File,cap:usize)->Result<Vec<u8>>{
 let before=identity(file_raw(file),false)?;if before.size>cap as u64{return Err(Fault::Unsupported)}
 file.seek(SeekFrom::Start(0)).map_err(|_|Fault::Io)?;let mut b=Vec::with_capacity(before.size as usize);
 (&mut *file).take(cap as u64+1).read_to_end(&mut b).map_err(|_|Fault::Io)?;
 if b.len() as u64!=before.size||identity(file_raw(file),false)?!=before{return Err(Fault::Integrity)}Ok(b)
}
struct TailRing{data:Vec<u8>,next:usize,len:usize}
impl TailRing{
 fn new()->Self{Self{data:vec![0;MAX_TAIL],next:0,len:0}}
 fn append(&mut self,b:&[u8]){let n=b.len().min(MAX_TAIL);let b=&b[b.len()-n..];let first=n.min(MAX_TAIL-self.next);self.data[self.next..self.next+first].copy_from_slice(&b[..first]);if n>first{self.data[..n-first].copy_from_slice(&b[first..])}self.next=(self.next+n)%MAX_TAIL;self.len=(self.len+n).min(MAX_TAIL);}
 fn into_tail(mut self)->Vec<u8>{if self.len<MAX_TAIL{self.data.truncate(self.len)}else{self.data.rotate_left(self.next)}self.data}
}
fn read_segment(d:&PrivateDirectory,session:Uuid,index:u32,e:Entry,mut tail:Option<&mut TailRing>)->Result<[u8;32]>{
 let size=e.closed.ok_or(Fault::Identity)?;if size>16*1024*1024{return Err(Fault::Unsupported)}
 let mut f=d.reopen_closed(session,index,e)?;let mut hasher=Sha256::new();let mut left=size;let mut b=[0u8;CHUNK];
 while left>0{let n=(left as usize).min(b.len());f.read_exact(&mut b[..n]).map_err(|_|Fault::Io)?;hasher.update(&b[..n]);if let Some(t)=tail.as_deref_mut(){t.append(&b[..n]);}left-=n as u64;}
 if f.read(&mut b[..1]).map_err(|_|Fault::Io)?!=0||identity(file_raw(&f),false)?!=e.id{return Err(Fault::Integrity)}Ok(hasher.finalize().into())
}
fn encode_receipt(d:&PrivateDirectory,session:Uuid,count:u32,format:Format)->Result<(Vec<u8>,ClosedLog)>{
 let entries=d.entries(session,count)?;let mut bytes=Vec::with_capacity(RCAP);bytes.extend_from_slice(format.rmagic());bytes.extend_from_slice(session.as_bytes());put_object(&mut bytes,d.0.parent.id);put_object(&mut bytes,d.0.id);bytes.extend_from_slice(&count.to_le_bytes());let mut total=0u64;
 for(i,e)in entries.into_iter().enumerate(){let size=e.closed.ok_or(Fault::Identity)?;total=total.checked_add(size).filter(|n|*n<=TOTAL_LIMIT).ok_or(Fault::Unsupported)?;let sha=match format{Format::GeneratedV1=>read_segment(d,session,i as u32+1,e,None)?,Format::ApplicationV2=>{let _held=d.reopen_closed(session,i as u32+1,e)?;e.digest.ok_or(Fault::Identity)?}};put_identity(&mut bytes,e.id);bytes.extend_from_slice(&sha);}
 let hash=digest(&bytes);bytes.extend_from_slice(&hash);Ok((bytes,ClosedLog{session,segments:count,bytes:total}))
}
fn decode_receipt(d:&PrivateDirectory,row:&Row,b:&[u8],format:Format)->Result<Vec<VerifiedSegment>>{
 if b.len()<RHEAD+RENTRY+32||b.len()>RCAP||digest(b)!=row.receipt_hash{return Err(Fault::Integrity)}
 let (body,checksum)=b.split_at(b.len()-32);if digest(body).as_slice()!=checksum{return Err(Fault::Integrity)}
 let mut c=Cursor{bytes:body,offset:0};if c.take::<8>()?!=*format.rmagic()||c.uuid()?!=row.meta.session||!c.object_matches(d.0.parent.id)?||!c.object_matches(d.0.id)?{return Err(Fault::Identity)}
 let n=c.u32()?;if n!=row.meta.segments||n==0||n>MAX_SEGMENTS as u32||body.len()!=RHEAD+n as usize*RENTRY{return Err(Fault::Integrity)}
 let mut total=0u64;let mut entries=Vec::with_capacity(n as usize);for _ in 0..n{let id=c.identity()?;let digest=c.take::<32>()?;if id.volume!=d.0.id.volume||id.size>16*1024*1024{return Err(Fault::Identity)}total=total.checked_add(id.size).filter(|n|*n<=TOTAL_LIMIT).ok_or(Fault::Unsupported)?;entries.push(VerifiedSegment{entry:Entry{id,closed:Some(id.size),digest:Some(digest)},digest});}
 if c.offset!=body.len()||total!=row.meta.bytes{return Err(Fault::Integrity)}Ok(entries)
}
#[cfg(test)]fn decode_catalog(bytes:&[u8])->Result<Vec<Row>>{decode_catalog_format(bytes,Format::GeneratedV1)}
fn decode_catalog_format(bytes:&[u8],format:Format)->Result<Vec<Row>>{
 if bytes.len()<8||bytes.len()>CCAP||&bytes[..8]!=format.cmagic()||(bytes.len()-8)%CROW!=0{return Err(Fault::Integrity)}
 let mut rows=Vec::new();let mut seen=std::collections::BTreeSet::new();
 for part in bytes[8..].chunks_exact(CROW){let (body,checksum)=part.split_at(CROW-32);if digest(body).as_slice()!=checksum{return Err(Fault::Integrity)}let mut c=Cursor{bytes:body,offset:0};let session=c.uuid()?;let total=c.u64()?;let count=c.u32()?;let receipt_hash=c.take::<32>()?;if session.is_nil()||!seen.insert(session)||total>TOTAL_LIMIT||count==0||count>MAX_SEGMENTS as u32{return Err(Fault::Integrity)}rows.push(Row{meta:ClosedLog{session,segments:count,bytes:total},receipt_hash});}
 Ok(rows)
}
fn encode_row(row:&Row)->Vec<u8>{let mut b=Vec::with_capacity(CROW);b.extend_from_slice(row.meta.session.as_bytes());b.extend_from_slice(&row.meta.bytes.to_le_bytes());b.extend_from_slice(&row.meta.segments.to_le_bytes());b.extend_from_slice(&row.receipt_hash);let hash=digest(&b);b.extend_from_slice(&hash);b}
impl ApplicationParent{
 fn history_scope(&self,format:Format)->Result<OwnerSid>{
  let allowed=matches!((self.1,format),(HistoryProvenance::GeneratedFixture,Format::GeneratedV1)|(HistoryProvenance::Application,Format::ApplicationV2)|(HistoryProvenance::GeneratedApplicationFixture,Format::ApplicationV2));
  if !allowed{return Err(Fault::Unsupported)}self.0.check()?;let sid=OwnerSid::get()?;sid.verify(raw(&self.0.dir))?;Ok(sid)
 }
 fn catalog_rows(&self,sid:&OwnerSid,format:Format)->Result<Vec<Row>>{
  let mut file=match open_file(raw(&self.0.dir),format.catalog(),sid,false){Ok(f)=>f,Err(Fault::Native(s)) if s==STATUS_OBJECT_NAME_NOT_FOUND=>return Ok(Vec::new()),Err(e)=>return Err(e)};
  let bytes=read_bounded(&mut file,CCAP)?;decode_catalog_format(&bytes,format)
 }
 fn append_catalog(&self,sid:&OwnerSid,row:&Row,format:Format)->Result<()>{
  let _guard=self.2.lock().map_err(|_|Fault::Identity)?;self.0.check()?;sid.verify(raw(&self.0.dir))?;
  let (mut file,fresh)=match create_secure(raw(&self.0.dir),format.catalog(),false,sid){Ok(h)=>(File::from(h),true),Err(Fault::Collision)=>(open_file(raw(&self.0.dir),format.catalog(),sid,true)?,false),Err(e)=>return Err(e)};
  if fresh{file.write_all(format.cmagic()).map_err(|_|Fault::Io)?;file.sync_all().map_err(|_|Fault::Io)?;}
  let before=read_bounded(&mut file,CCAP)?;let rows=decode_catalog_format(&before,format)?;if rows.len()>=CATALOG_CAP||rows.iter().any(|r|r.meta.session==row.meta.session){return Err(Fault::Collision)}
  let encoded=encode_row(row);file.seek(SeekFrom::End(0)).map_err(|_|Fault::Io)?;file.write_all(&encoded).map_err(|_|Fault::Io)?;file.sync_all().map_err(|_|Fault::Io)?;
  let mut expected=before;expected.extend_from_slice(&encoded);if read_bounded(&mut file,CCAP)?!=expected{return Err(Fault::Integrity)}sid.verify(file_raw(&file))?;Ok(())
 }
 /// Only a closed generated session from this exact parent. Receipt created once,
 /// flushed/verified before catalogue append. Crash/partial append fails closed.
 pub fn seal_generated_closed(&self,dir:&PrivateDirectory,session:Uuid,count:u32)->Result<ClosedLog>{self.seal_closed(dir,session,count,Format::GeneratedV1)}
 /// Application v2: only new segments from this exact authenticated parent;
 /// incremental digest avoids reading the complete payload on session close.
 pub fn seal_application_closed(&self,dir:&PrivateDirectory,session:Uuid,count:u32)->Result<ClosedLog>{self.seal_closed(dir,session,count,Format::ApplicationV2)}
 fn seal_closed(&self,dir:&PrivateDirectory,session:Uuid,count:u32,format:Format)->Result<ClosedLog>{
  let sid=self.history_scope(format)?;if !Arc::ptr_eq(&self.0,&dir.0.parent)||session.is_nil()||dir.0.path.file_name().and_then(|s|s.to_str())!=Some(format!("session-log-{session}").as_str()){return Err(Fault::Identity)}dir.0.check()?;
  let (bytes,meta)=encode_receipt(dir,session,count,format)?;let mut f=File::from(create_secure(raw(&dir.0.dir),format.receipt(),false,&sid)?);
  f.write_all(&bytes).map_err(|_|Fault::Io)?;f.sync_all().map_err(|_|Fault::Io)?;if read_bounded(&mut f,RCAP)?!=bytes{return Err(Fault::Integrity)}sid.verify(file_raw(&f))?;drop(f);
  let mut verify=open_file(raw(&dir.0.dir),format.receipt(),&sid,false)?;if read_bounded(&mut verify,RCAP)?!=bytes{return Err(Fault::Integrity)}drop(verify);
  let row=Row{meta:meta.clone(),receipt_hash:digest(&bytes)};self.append_catalog(&sid,&row,format)?;Ok(meta)
 }
 /// Catalogue metadata only; exact generated root, no directory scans or file paths.
 /// Each selected row still requires full receipt/segment validation at read time.
 pub fn generated_closed_catalog(&self)->Result<Vec<ClosedLog>>{self.closed_catalog(Format::GeneratedV1)}
 pub fn application_closed_catalog(&self)->Result<Vec<ClosedLog>>{self.closed_catalog(Format::ApplicationV2)}
 fn closed_catalog(&self,format:Format)->Result<Vec<ClosedLog>>{let sid=self.history_scope(format)?;let _guard=self.2.lock().map_err(|_|Fault::Identity)?;Ok(self.catalog_rows(&sid,format)?.into_iter().map(|r|r.meta).collect())}
 fn open_historical(&self,session:Uuid,sid:OwnerSid)->Result<PrivateDirectory>{
  self.0.check()?;let name=format!("session-log-{session}");let mut n=leaf(&name)?;
  let dir=native(&mut n,raw(&self.0.dir),FILE_LIST_DIRECTORY|FILE_TRAVERSE|FILE_READ_ATTRIBUTES|READ_CONTROL|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
  let id=identity(raw(&dir),true)?;ntfs(raw(&dir))?;if id.volume!=self.0.id.volume{return Err(Fault::Identity)}sid.verify(raw(&dir))?;
  let root=PrivateDirectory(Arc::new(Root{parent:self.0.clone(),dir,id,sid,path:self.0.path.join(name),manifest:Mutex::new(BTreeMap::new())}));root.0.check()?;Ok(root)
 }
 /// All selected segment hashes and identities verified, bounded 64KiB tail.
 /// No partial content returned on any stale/corrupt/missing/unsafe component.
 pub fn read_generated_history(&self,session:Uuid)->Result<HistoricalTail>{self.read_history(session,Format::GeneratedV1)}
 pub fn read_application_history(&self,session:Uuid)->Result<HistoricalTail>{self.read_history(session,Format::ApplicationV2)}
 fn read_history(&self,session:Uuid,format:Format)->Result<HistoricalTail>{
  let sid=self.history_scope(format)?;let row={let _guard=self.2.lock().map_err(|_|Fault::Identity)?;self.catalog_rows(&sid,format)?.into_iter().find(|r|r.meta.session==session).ok_or(Fault::Identity)?};
  let dir=self.open_historical(session,sid)?;let mut f=open_file(raw(&dir.0.dir),format.receipt(),&dir.0.sid,false)?;let b=read_bounded(&mut f,RCAP)?;let entries=decode_receipt(&dir,&row,&b,format)?;
  let mut tail=TailRing::new();for (i,e) in entries.into_iter().enumerate(){if read_segment(&dir,session,i as u32+1,e.entry,Some(&mut tail))?!=e.digest{return Err(Fault::Integrity)}}
  dir.0.check()?;if read_bounded(&mut f,RCAP)?!=b{return Err(Fault::Integrity)}
  // Catalogue append can proceed during a long explicit history hash; verify
  // the exact selected row again before releasing any content.
  let sid=self.history_scope(format)?;let _guard=self.2.lock().map_err(|_|Fault::Identity)?;
  if self.catalog_rows(&sid,format)?.into_iter().find(|r|r.meta.session==session).as_ref()!=Some(&row){return Err(Fault::Integrity)}
  let bytes=tail.into_tail();Ok(HistoricalTail{total:row.meta.bytes,truncated:row.meta.bytes>bytes.len() as u64,bytes})
 }
}

#[cfg(test)]mod tests{
 use super::*;
 fn fixture()->PathBuf{let path=std::env::temp_dir().join(format!("tac-g03-known-hosts-probe-{}",Uuid::new_v4()));fs::create_dir(&path).unwrap();path}
 fn payload()->Vec<u8>{(0..75001).map(|i|(i%251)as u8).collect()}
 fn write_closed(parent:&ApplicationParent,id:Uuid)->ClosedLog{let d=parent.session(id).unwrap();let data=payload();let mut a=d.create_segment(id,1,40000).unwrap();a.write_all(&data[..40000]).unwrap();assert!(parent.seal_generated_closed(&d,id,1).is_err());a.finish().unwrap();let mut b=d.create_segment(id,2,40000).unwrap();b.write_all(&data[40000..]).unwrap();b.finish().unwrap();let row=parent.seal_generated_closed(&d,id,2).unwrap();assert!(parent.seal_generated_closed(&d,id,2).is_err());row}
 #[test] #[ignore] fn history_child(){let root=PathBuf::from(std::env::var_os("TAC_GENERATED_HISTORY_ROOT").expect("generated child only"));let id=Uuid::parse_str(&std::env::var("TAC_GENERATED_HISTORY_ID").unwrap()).unwrap();let p=ApplicationParent::generated_probe(&root).unwrap();let list=p.generated_closed_catalog().unwrap();assert_eq!(list,vec![ClosedLog{session:id,segments:2,bytes:75001}]);let tail=p.read_generated_history(id).unwrap();let data=payload();assert_eq!(tail,HistoricalTail{total:75001,truncated:true,bytes:data[data.len()-MAX_TAIL..].to_vec()});assert!(p.read_generated_history(Uuid::new_v4()).is_err());println!("INDEPENDENT PROCESS GENERATED PROTECTED HISTORY PASS: 2 segments, 75001 bytes verified, 65536-byte tail exact");}
 #[test] fn independent_process_closed_catalog_and_bounded_tail(){let root=fixture();let id=Uuid::new_v4();{let p=ApplicationParent::generated_probe(&root).unwrap();assert!(p.generated_closed_catalog().unwrap().is_empty());let row=write_closed(&p,id);assert_eq!(row,ClosedLog{session:id,segments:2,bytes:75001});}
 let out=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","private_log::history::tests::history_child","--ignored","--nocapture"]).env("TAC_GENERATED_HISTORY_ROOT",&root).env("TAC_GENERATED_HISTORY_ID",id.to_string()).output().unwrap();let text=String::from_utf8_lossy(&out.stdout);assert!(out.status.success()&&text.contains("INDEPENDENT PROCESS GENERATED PROTECTED HISTORY PASS"));println!("{}",text);
 let p=ApplicationParent::generated_probe(&root).unwrap();assert_eq!(p.generated_closed_catalog().unwrap().len(),1);}
 #[test] fn generated_receipt_and_data_tamper_refused(){let root=fixture();let id=Uuid::new_v4();let session_path;{let p=ApplicationParent::generated_probe(&root).unwrap();write_closed(&p,id);session_path=p.0.path.join(format!("session-log-{id}"));}
 let path=session_path.join(name(id,2).unwrap());let mut data=fs::OpenOptions::new().write(true).open(&path).unwrap();data.write_all(b"tamper").unwrap();data.sync_all().unwrap();drop(data);let p=ApplicationParent::generated_probe(&root).unwrap();assert!(p.read_generated_history(id).is_err());drop(p);
 let mut receipt=fs::OpenOptions::new().write(true).open(session_path.join(RECEIPT)).unwrap();receipt.write_all(b"badmagic").unwrap();receipt.sync_all().unwrap();drop(receipt);let p=ApplicationParent::generated_probe(&root).unwrap();assert!(p.read_generated_history(id).is_err());println!("same-user generated data/receipt alteration refused without content return");}
 #[test] fn generated_receipt_independent_corruption_and_normal_gate(){let root=fixture();let id=Uuid::new_v4();let path;{let mut p=ApplicationParent::generated_probe(&root).unwrap();write_closed(&p,id);assert!(p.read_generated_history(id).is_ok());path=p.0.path.join(format!("session-log-{id}")).join(RECEIPT);p.1=HistoryProvenance::Application;assert!(p.generated_closed_catalog().is_err());assert!(p.read_generated_history(id).is_err());}
 let mut f=fs::OpenOptions::new().write(true).open(&path).unwrap();f.write_all(b"tamper!!").unwrap();f.sync_all().unwrap();drop(f);let p=ApplicationParent::generated_probe(&root).unwrap();assert!(p.read_generated_history(id).is_err());println!("fresh intact segments with corrupted receipt denied; normal-root capability closed");}
 #[test] fn generated_replacement_session_directory_refused(){let root=fixture();let id=Uuid::new_v4();let path;{let p=ApplicationParent::generated_probe(&root).unwrap();write_closed(&p,id);path=p.0.path.join(format!("session-log-{id}"));}
 let displaced=path.with_file_name(format!("displaced-{id}"));fs::rename(&path,&displaced).unwrap();fs::create_dir(&path).unwrap();let p=ApplicationParent::generated_probe(&root).unwrap();assert!(p.read_generated_history(id).is_err());assert!(displaced.join(RECEIPT).is_file());println!("generated session directory substitution refused, displaced originals preserved");}
 #[test] fn generated_catalog_partial_and_duplicate_rejected(){let root=fixture();let id=Uuid::new_v4();let path;{let p=ApplicationParent::generated_probe(&root).unwrap();write_closed(&p,id);path=p.0.path.join(CATALOG);}
 let mut f=fs::OpenOptions::new().append(true).open(&path).unwrap();f.write_all(b"partial").unwrap();f.sync_all().unwrap();drop(f);let p=ApplicationParent::generated_probe(&root).unwrap();assert!(p.generated_closed_catalog().is_err());assert!(p.read_generated_history(id).is_err());let row=Row{meta:ClosedLog{session:id,segments:1,bytes:0},receipt_hash:[0;32]};let mut bytes=CMAGIC.to_vec();bytes.extend(encode_row(&row));bytes.extend(encode_row(&row));assert!(decode_catalog(&bytes).is_err());assert!(decode_catalog(&vec![0;CCAP+1]).is_err());println!("partial/duplicate/oversized catalogue refused; no repair/delete");}

 #[test]fn application_v2_new_only_receipts_and_independent_restart(){
  let root=fixture();let old=Uuid::new_v4();let new=Uuid::new_v4();let old_catalog;
  {let p=ApplicationParent::generated_probe(&root).unwrap();write_closed(&p,old);assert!(p.application_closed_catalog().is_err());old_catalog=fs::read(p.0.path.join(CATALOG)).unwrap();}
  {let p=ApplicationParent::generated_application_probe(&root).unwrap();assert!(p.generated_closed_catalog().is_err());assert!(p.application_closed_catalog().unwrap().is_empty());assert!(p.read_application_history(old).is_err());
   let d=p.session(new).unwrap();let data=payload();let mut a=d.create_segment(new,1,40000).unwrap();a.write_all(&data[..40000]).unwrap();assert!(p.seal_application_closed(&d,new,1).is_err());a.finish().unwrap();
   let mut b=d.create_segment(new,2,40000).unwrap();b.write_all(&data[40000..]).unwrap();b.finish().unwrap();
   assert_eq!(p.seal_application_closed(&d,new,2).unwrap(),ClosedLog{session:new,segments:2,bytes:75001});assert!(p.seal_application_closed(&d,new,2).is_err());
   assert!(!d.0.path.join(RECEIPT).exists());assert!(d.0.path.join(APP_RECEIPT).is_file());drop(d);
   assert_eq!(p.read_application_history(new).unwrap().bytes,data[data.len()-MAX_TAIL..]);assert_eq!(fs::read(p.0.path.join(CATALOG)).unwrap(),old_catalog);}
  let out=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","private_log::history::tests::application_history_child","--ignored","--nocapture"]).env("TAC_GENERATED_HISTORY_ROOT",&root).env("TAC_GENERATED_HISTORY_ID",new.to_string()).output().unwrap();
  let text=String::from_utf8_lossy(&out.stdout);assert!(out.status.success()&&text.contains("INDEPENDENT APPLICATION V2 GENERATED FORMAT PASS"));println!("{}",text);
  let p=ApplicationParent::generated_application_probe(&root).unwrap();assert_eq!(p.application_closed_catalog().unwrap().len(),1);assert!(p.read_application_history(old).is_err());assert_eq!(fs::read(p.0.path.join(CATALOG)).unwrap(),old_catalog);
 }
 #[test]#[ignore]fn application_history_child(){
  let root=PathBuf::from(std::env::var_os("TAC_GENERATED_HISTORY_ROOT").unwrap());let id=Uuid::parse_str(&std::env::var("TAC_GENERATED_HISTORY_ID").unwrap()).unwrap();let p=ApplicationParent::generated_application_probe(&root).unwrap();let data=payload();
  assert_eq!(p.application_closed_catalog().unwrap(),vec![ClosedLog{session:id,segments:2,bytes:data.len() as u64}]);
  let tail=p.read_application_history(id).unwrap();assert!(tail.truncated);assert_eq!(tail.total,data.len() as u64);assert_eq!(tail.bytes,data[data.len()-MAX_TAIL..]);
  println!("INDEPENDENT APPLICATION V2 GENERATED FORMAT PASS");
 }
 #[test]fn application_v2_tamper_before_seal_and_after_read_refused(){
  let root=fixture();let id=Uuid::new_v4();let after=Uuid::new_v4();let catalog;
  {let p=ApplicationParent::generated_application_probe(&root).unwrap();let d=p.session(id).unwrap();let mut a=d.create_segment(id,1,128).unwrap();a.write_all(b"synthetic-first").unwrap();a.finish().unwrap();
   let mut edit=fs::OpenOptions::new().write(true).open(d.0.path.join(name(id,1).unwrap())).unwrap();edit.write_all(b"tamper").unwrap();edit.sync_all().unwrap();drop(edit);
   assert!(p.seal_application_closed(&d,id,1).is_err());assert!(p.application_closed_catalog().unwrap().is_empty());drop(d);
   let d=p.session(after).unwrap();let mut a=d.create_segment(after,1,128).unwrap();a.write_all(b"synthetic-second").unwrap();a.finish().unwrap();p.seal_application_closed(&d,after,1).unwrap();drop(d);assert_eq!(p.read_application_history(after).unwrap().bytes,b"synthetic-second");catalog=p.0.path.join(APP_CATALOG);}
  let mut f=fs::OpenOptions::new().append(true).open(&catalog).unwrap();f.write_all(b"partial").unwrap();f.sync_all().unwrap();drop(f);
  let p=ApplicationParent::generated_application_probe(&root).unwrap();assert!(p.application_closed_catalog().is_err());assert!(p.read_application_history(after).is_err());println!("V2 tamper before close receipt and partial catalogue refused; no repair or deletion");
 }

 #[test]fn tail_ring_exact_partial_and_wrap(){
  for n in [0,1,16384,65535,65536,65537,75001,131079]{let data:Vec<u8>=(0..n).map(|i|(i%251)as u8).collect();let mut ring=TailRing::new();for b in data.chunks(8191){ring.append(b)}assert_eq!(ring.into_tail(),data[data.len().saturating_sub(MAX_TAIL)..]);}
 }
 #[test]fn application_v2_close_digest_timing_generated_only(){
  use std::time::Instant;
  const SIZE:usize=16*1024*1024;let block:Vec<u8>=(0..CHUNK).map(|i|(i%251)as u8).collect();
  for format in [Format::GeneratedV1,Format::ApplicationV2,Format::ApplicationV2,Format::GeneratedV1]{
   let root=fixture();let p=if format==Format::ApplicationV2{ApplicationParent::generated_application_probe(&root).unwrap()}else{ApplicationParent::generated_probe(&root).unwrap()};
   let id=Uuid::new_v4();let d=p.session(id).unwrap();let mut w=d.create_segment(id,1,SIZE as u64).unwrap();for _ in 0..SIZE/CHUNK{w.write_all(&block).unwrap()}w.finish().unwrap();
   let now=Instant::now();let row=if format==Format::ApplicationV2{p.seal_application_closed(&d,id,1).unwrap()}else{p.seal_generated_closed(&d,id,1).unwrap()};let duration=now.elapsed();drop(d);
   assert_eq!(row.bytes,SIZE as u64);let tail=if format==Format::ApplicationV2{p.read_application_history(id).unwrap()}else{p.read_generated_history(id).unwrap()};assert_eq!(tail.bytes.len(),MAX_TAIL);assert!(tail.bytes.chunks(CHUNK).all(|b|b==block));
   println!("GENERATED CLOSE RECEIPT format={} size={} elapsed_us={} tail={} bytes verified",if format==Format::ApplicationV2{"v2-stream-digest"}else{"v1-full-reread"},SIZE,duration.as_micros(),tail.bytes.len());
  }
 }
}

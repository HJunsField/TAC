//! Reviewed Windows-only user move/size lock for an exact, process-owned
//! top-level window on its own GUI thread. Does not claim OS snap, display
//! changes, foreign programs, or programmatic SetWindowPos are prohibited.
//! No global hooks, no user HWND discovery. Core app remains forbid(unsafe_code).
#![cfg(all(windows,target_pointer_width="64"))]
#![deny(unsafe_op_in_unsafe_fn)]
use std::ptr::null_mut;
#[cfg(test)]use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND,WPARAM,LPARAM,LRESULT,GetLastError,SetLastError,RECT};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId,GetCurrentThreadId};
use windows_sys::Win32::UI::Shell::{DefSubclassProc,GetWindowSubclass,RemoveWindowSubclass,SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
const SUBCLASS_ID:usize=0x5441_434c; // private callback+ID, no global hook
const STYLE_MASK:u32=WS_THICKFRAME|WS_MAXIMIZEBOX;
const FLAGS:usize=3;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Status{pub installed:bool,pub frame_fixed:bool}
pub fn token_for_lease(bytes:[u8;16])->usize{
    let a=u64::from_le_bytes(bytes[..8].try_into().unwrap());
    let b=u64::from_le_bytes(bytes[8..].try_into().unwrap());
    let raw=((a^b.rotate_left(17))as usize)&!FLAGS;
    if raw==0{4}else{raw}
}
fn check_token(token:usize)->Result<(),&'static str>{if token==0||token&FLAGS!=0{Err("invalid window lock generation")}else{Ok(())}}
fn validate(raw:isize)->Result<HWND,&'static str>{
    let hwnd=raw as HWND;
    if hwnd.is_null(){return Err("invalid child window")}
    let mut pid=0;
    // Must be the same process, exact top-level, and the calling GUI thread.
    let ok=unsafe{IsWindow(hwnd)!=0&&GetWindowThreadProcessId(hwnd,&mut pid)==GetCurrentThreadId()&&pid==GetCurrentProcessId()&&GetAncestor(hwnd,GA_ROOT)==hwnd};
    if !ok{return Err("window is not on its owning GUI thread")}if style(hwnd)?&WS_CHILD!=0{return Err("native child lock requires a top-level window")}Ok(hwnd)
}
fn style(hwnd:HWND)->Result<u32,&'static str>{
    unsafe{SetLastError(0);let value=GetWindowLongPtrW(hwnd,GWL_STYLE);if value==0&&GetLastError()!=0{return Err("window style read failed")}Ok(value as u32)}
}
fn set_style_bits(hwnd:HWND,mask:u32)->Result<(),&'static str>{
    let old=style(hwnd)?;let new=(old&!STYLE_MASK)|(mask&STYLE_MASK);
    unsafe{
        SetLastError(0);let result=SetWindowLongPtrW(hwnd,GWL_STYLE,new as i32 as isize);
        if result==0&&GetLastError()!=0{return Err("window style write failed")}
        if SetWindowPos(hwnd,null_mut(),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_NOZORDER|SWP_NOACTIVATE|SWP_FRAMECHANGED)==0{return Err("window frame refresh failed")}
    }
    if style(hwnd)?&STYLE_MASK!=mask&STYLE_MASK{return Err("window frame style mismatch")}Ok(())
}
fn geometry(hwnd:HWND)->Result<(i32,i32,i32,i32),&'static str>{
    let mut r=RECT{left:0,top:0,right:0,bottom:0};if unsafe{GetWindowRect(hwnd,&mut r)}==0{return Err("window geometry unavailable")}Ok((r.left,r.top,r.right,r.bottom))
}
fn info(hwnd:HWND)->Option<usize>{
    let mut data=0usize;
    if unsafe{GetWindowSubclass(hwnd,Some(frame_proc),SUBCLASS_ID,&mut data)}!=0{Some(data)}else{None}
}
fn pack(token:usize,mask:u32)->usize{token|usize::from(mask&WS_THICKFRAME!=0)|(usize::from(mask&WS_MAXIMIZEBOX!=0)<<1)}
fn unpack(data:usize)->u32{(if data&1!=0{WS_THICKFRAME}else{0})|(if data&2!=0{WS_MAXIMIZEBOX}else{0})}
fn frame_hit(code:usize)->bool{matches!(code as u32,HTCAPTION|HTLEFT|HTRIGHT|HTTOP|HTTOPLEFT|HTTOPRIGHT|HTBOTTOM|HTBOTTOMLEFT|HTBOTTOMRIGHT|HTSIZE)}
unsafe extern "system" fn frame_proc(hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM,id:usize,_data:usize)->LRESULT{
    // Keep ordinary caption buttons, keyboard/menu close, minimize, client
    // input, DPI/display messages, and other subclass chains untouched.
    if msg==WM_NCDESTROY{let _=unsafe{RemoveWindowSubclass(hwnd,Some(frame_proc),id)};return unsafe{DefSubclassProc(hwnd,msg,w,l)}}
    if msg==WM_SYSCOMMAND&&matches!((w&0xfff0)as u32,SC_MOVE|SC_SIZE|SC_MAXIMIZE){return 0}
    if (msg==WM_NCLBUTTONDOWN||msg==WM_NCLBUTTONDBLCLK)&&frame_hit(w){return 0}
    unsafe{DefSubclassProc(hwnd,msg,w,l)}
}
pub fn status(raw:isize,token:usize)->Result<Status,&'static str>{
    check_token(token)?;let hwnd=validate(raw)?;
    match info(hwnd){None=>Ok(Status{installed:false,frame_fixed:false}),Some(data)=>{
        if data&!FLAGS!=token{return Err("stale window lock generation")}
        Ok(Status{installed:true,frame_fixed:style(hwnd)?&STYLE_MASK==0})
    }}
}
pub fn lock(raw:isize,token:usize)->Result<Status,&'static str>{
    check_token(token)?;let hwnd=validate(raw)?;
    if let Some(data)=info(hwnd){if data&!FLAGS!=token{return Err("stale window lock generation")}let s=status(raw,token)?;if !s.frame_fixed{return Err("window lock needs recovery")}return Ok(s)}
    if unsafe{IsIconic(hwnd)!=0||IsZoomed(hwnd)!=0}{return Err("restore child window before locking")}
    let before=geometry(hwnd)?;let original=style(hwnd)?&STYLE_MASK;let data=pack(token,original);
    if unsafe{SetWindowSubclass(hwnd,Some(frame_proc),SUBCLASS_ID,data)}==0{return Err("window message lock install failed")}
    let ok=set_style_bits(hwnd,0).and_then(|_|{if geometry(hwnd)?!=before{return Err("window geometry changed during lock")}let s=status(raw,token)?;if !s.installed||!s.frame_fixed{return Err("window lock verification failed")}Ok(s)});
    if ok.is_err(){
        // Restore the exact affected style bits before removing our callback.
        // If cleanup fails, keep the matching token installed so unlock can recover.
        if set_style_bits(hwnd,original).is_ok(){let _=unsafe{RemoveWindowSubclass(hwnd,Some(frame_proc),SUBCLASS_ID)};}
        return Err("window lock failed; check lock state")
    }ok
}
pub fn unlock(raw:isize,token:usize)->Result<Status,&'static str>{
    check_token(token)?;let hwnd=validate(raw)?;
    let Some(data)=info(hwnd) else{return Ok(Status{installed:false,frame_fixed:false})};
    if data&!FLAGS!=token{return Err("stale window lock generation")}
    let before=geometry(hwnd)?;set_style_bits(hwnd,unpack(data))?;
    if geometry(hwnd)?!=before{return Err("window geometry changed during unlock; check lock state")}
    if unsafe{RemoveWindowSubclass(hwnd,Some(frame_proc),SUBCLASS_ID)}==0||info(hwnd).is_some(){return Err("window lock removal not confirmed")}
    status(raw,token)
}
/// Generated actual child probe only, called by test-gated owner command.
/// Sends only synthetic move/size system messages to an already locked exact
/// HWND after validating same GUI thread and matching lease token.
pub fn probe_locked_messages(raw:isize,token:usize)->Result<bool,&'static str>{
    let hwnd=validate(raw)?;let s=status(raw,token)?;if !s.installed||!s.frame_fixed{return Err("test requires verified lock")}
    let before=geometry(hwnd)?;
    for command in [SC_MOVE,SC_SIZE,SC_MAXIMIZE]{unsafe{SendMessageW(hwnd,WM_SYSCOMMAND,command as usize,0)};}
    // NC click intercepted before DefWindowProc can enter a modal move loop.
    for hit in [HTCAPTION,HTLEFT,HTRIGHT,HTTOP,HTBOTTOM,HTTOPLEFT,HTTOPRIGHT,HTBOTTOMLEFT,HTBOTTOMRIGHT]{
        unsafe{SendMessageW(hwnd,WM_NCLBUTTONDOWN,hit as usize,0)};
    }
    Ok(geometry(hwnd)?==before&&status(raw,token)?==s)
}
#[cfg(test)]mod tests{
 use super::*;
 use std::sync::atomic::{AtomicUsize,Ordering};
 use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
 const PROBE:usize=0x1357;
 static MOVE:AtomicUsize=AtomicUsize::new(0);static OTHER:AtomicUsize=AtomicUsize::new(0);
 unsafe extern "system" fn test_proc(h:HWND,m:u32,w:WPARAM,l:LPARAM)->LRESULT{
    if m==WM_SYSCOMMAND||m==WM_NCLBUTTONDOWN||m==WM_NCLBUTTONDBLCLK{
       if m==WM_SYSCOMMAND&&matches!((w&0xfff0)as u32,SC_MOVE|SC_SIZE|SC_MAXIMIZE)||m!=WM_SYSCOMMAND&&frame_hit(w){MOVE.fetch_add(1,Ordering::SeqCst);}else{OTHER.fetch_add(1,Ordering::SeqCst);}return PROBE as LRESULT
    }unsafe{DefWindowProcW(h,m,w,l)}
 }
 struct Fixture{hwnd:HWND}
 impl Drop for Fixture{fn drop(&mut self){if !self.hwnd.is_null(){unsafe{DestroyWindow(self.hwnd)};}}}
 fn fixture(style:u32)->Fixture{
    let class:Vec<u16>="TACWindowLockSyntheticTest".encode_utf16().chain(Some(0)).collect();
    let instance=unsafe{GetModuleHandleW(null())};
    let mut wc:WNDCLASSW=unsafe{std::mem::zeroed()};wc.lpfnWndProc=Some(test_proc);wc.hInstance=instance;wc.lpszClassName=class.as_ptr();
    unsafe{RegisterClassW(&wc)};
    let title:Vec<u16>="Generated TAC lock fixture".encode_utf16().chain(Some(0)).collect();
    let hwnd=unsafe{CreateWindowExW(0,class.as_ptr(),title.as_ptr(),style,40,50,420,280,null_mut(),null_mut(),instance,null())};assert!(!hwnd.is_null(),"generated window creation");Fixture{hwnd}
 }
 #[test]fn exact_owned_window_lock_restore_and_message_scope(){
    let a=fixture(WS_OVERLAPPEDWINDOW);let b=fixture(WS_OVERLAPPEDWINDOW);let ar=a.hwnd as isize;let br=b.hwnd as isize;
    let token=token_for_lease([3;16]);let other=token_for_lease([9;16]);let initial=style(a.hwnd).unwrap();let initial_b=style(b.hwnd).unwrap();let geom=geometry(a.hwnd).unwrap();let geom_b=geometry(b.hwnd).unwrap();let ex_a=unsafe{GetWindowLongPtrW(a.hwnd,GWL_EXSTYLE)};let ex_b=unsafe{GetWindowLongPtrW(b.hwnd,GWL_EXSTYLE)};
    assert!(std::thread::spawn(move||lock(ar,token)).join().unwrap().is_err());
    MOVE.store(0,Ordering::SeqCst);OTHER.store(0,Ordering::SeqCst);
    assert_eq!(lock(ar,token).unwrap(),Status{installed:true,frame_fixed:true});assert_eq!(geometry(a.hwnd).unwrap(),geom);assert_eq!(unsafe{GetWindowLongPtrW(a.hwnd,GWL_EXSTYLE)},ex_a);assert_eq!(style(a.hwnd).unwrap()&STYLE_MASK,0);assert!(lock(ar,other).is_err());assert!(unlock(ar,other).is_err());
    assert!(probe_locked_messages(ar,token).unwrap());assert_eq!(MOVE.load(Ordering::SeqCst),0);
    for cmd in [SC_MINIMIZE,SC_CLOSE,SC_RESTORE]{assert_eq!(unsafe{SendMessageW(a.hwnd,WM_SYSCOMMAND,cmd as usize,0)},PROBE as LRESULT)}
    assert_eq!(OTHER.load(Ordering::SeqCst),3);
    assert_eq!(unsafe{SendMessageW(b.hwnd,WM_SYSCOMMAND,SC_MOVE as usize,0)},PROBE as LRESULT);assert_eq!(MOVE.load(Ordering::SeqCst),1);
    assert_eq!(style(b.hwnd).unwrap(),initial_b);assert_eq!(geometry(b.hwnd).unwrap(),geom_b);assert_eq!(unsafe{GetWindowLongPtrW(b.hwnd,GWL_EXSTYLE)},ex_b);assert!(!status(br,token).unwrap().installed);
    assert_eq!(unlock(ar,token).unwrap(),Status{installed:false,frame_fixed:false});assert_eq!(style(a.hwnd).unwrap()&STYLE_MASK,initial&STYLE_MASK);assert_eq!(geometry(a.hwnd).unwrap(),geom);
    assert_eq!(unsafe{SendMessageW(a.hwnd,WM_SYSCOMMAND,SC_MOVE as usize,0)},PROBE as LRESULT);assert_eq!(MOVE.load(Ordering::SeqCst),2);
    assert!(lock(ar,other).unwrap().installed);drop(a);assert!(status(ar,other).is_err());
 }
 #[test]fn previously_nonresizable_exact_mask_restored(){let f=fixture(WS_OVERLAPPEDWINDOW&!WS_THICKFRAME);let raw=f.hwnd as isize;let token=token_for_lease([7;16]);let mask=style(f.hwnd).unwrap()&STYLE_MASK;assert!(lock(raw,token).unwrap().frame_fixed);assert!(!unlock(raw,token).unwrap().installed);assert_eq!(style(f.hwnd).unwrap()&STYLE_MASK,mask)}
}

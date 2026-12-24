use crate::{Error,Receipt,Task,TaskError,SftpConnection,TransferProgress,QUEUE_CAPACITY};
use tokio::{sync::{mpsc,watch},task::JoinHandle};
use tokio_util::sync::CancellationToken;


#[derive(Clone,Debug)]
pub enum TaskState{Queued,Progress(TransferProgress),Finished(Result<Receipt,TaskError>)}
pub struct TaskHandle{
    pub id:uuid::Uuid,
    cancel:CancellationToken,
    state:watch::Receiver<TaskState>,
}
impl TaskHandle{
    pub fn cancel(&self){self.cancel.cancel()}
    pub fn states(&self)->watch::Receiver<TaskState>{self.state.clone()}
}
#[derive(Debug,Error,PartialEq,Eq)]
pub enum QueueError{#[error("transfer queue full")]Full,#[error("transfer queue closed")]Closed}
struct Job{task:Task,cancel:CancellationToken,state:watch::Sender<TaskState>}
pub struct SftpQueue{
    jobs:mpsc::Sender<Job>,
    stop:CancellationToken,
    worker:Option<JoinHandle<()>>,
}
impl SftpQueue{
    /// Exactly one worker owns this SFTP connection; bounded jobs, one active
    /// transfer, progress coalesced by watch. Dropping a UI handle does not
    /// cancel a transfer. Use explicit cancel or shutdown.
    pub fn new(mut conn:SftpConnection)->Self{
        let stop=CancellationToken::new();
        let (jobs,mut receiver)=mpsc::channel::<Job>(QUEUE_CAPACITY);
        let worker=tokio::spawn(async move{
            while let Some(job)=receiver.recv().await{
                let outcome=if job.cancel.is_cancelled(){Err(Error::Cancelled.into())}else{
                    conn.execute_task(&job.task,&job.cancel,|p|{job.state.send_replace(TaskState::Progress(p));}).await
                };
                job.state.send_replace(TaskState::Finished(outcome));
            }
            let _=conn.close().await;
        });
        Self{jobs,stop,worker:Some(worker)}
    }
    pub fn try_enqueue(&self,task:Task)->Result<TaskHandle,QueueError>{
        if self.stop.is_cancelled(){return Err(QueueError::Closed)}
        let cancel=self.stop.child_token();
        let (state,rx)=watch::channel(TaskState::Queued);
        let job=Job{task,cancel:cancel.clone(),state};
        self.jobs.try_send(job).map_err(|e|match e{mpsc::error::TrySendError::Full(_)=>QueueError::Full,mpsc::error::TrySendError::Closed(_)=>QueueError::Closed})?;
        Ok(TaskHandle{id:uuid::Uuid::new_v4(),cancel,state:rx})
    }
    /// Close intake, cancel active and queued tasks, and wait for owned
    /// cleanup/connection closure. The worker is not abruptly aborted.
    pub async fn shutdown(mut self)->Result<(),QueueError>{
        self.stop.cancel();
        // Drop the real sender while preserving a placeholder for Drop.
        let (closed,rx)=mpsc::channel(1);drop(rx);
        drop(std::mem::replace(&mut self.jobs,closed));
        if let Some(worker)=self.worker.take(){worker.await.map_err(|_|QueueError::Closed)?}
        Ok(())
    }
}
impl Drop for SftpQueue{fn drop(&mut self){self.stop.cancel()}}

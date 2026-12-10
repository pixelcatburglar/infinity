//! Scoped one-shot scheduling barrier at the real terminal prepare/lock boundary.
//! It pauses only an already prepared operation; no facts, plans, receipts or
//! business outcomes are supplied by this fixture. Dropping the scope releases it.
use std::sync::Mutex;
use tokio::sync::oneshot;
struct Entry { project:String, reached:oneshot::Sender<()>, resume:oneshot::Receiver<()> }
fn slot()->&'static Mutex<Option<Entry>> { static SLOT:Mutex<Option<Entry>>=Mutex::new(None); &SLOT }
pub(super) struct Barrier { project:String, reached:Option<oneshot::Receiver<()>>, resume:Option<oneshot::Sender<()>> }
impl Barrier {
    pub(super) fn loss(ship:i64)->Self{assert!(ship>0);Self::install(&format!("loss:{ship}"))}
    pub(super) fn install(project:&str)->Self {
        let(reached_tx,reached)=oneshot::channel();let(resume,resume_rx)=oneshot::channel();
        let mut slot=slot().lock().unwrap();assert!(slot.is_none(),"only one terminal scheduling barrier may be installed");
        *slot=Some(Entry{project:project.into(),reached:reached_tx,resume:resume_rx});
        Self{project:project.into(),reached:Some(reached),resume:Some(resume)}
    }
    pub(super) async fn reached(&mut self){
        tokio::time::timeout(std::time::Duration::from_secs(5),self.reached.take().unwrap()).await
            .expect("real terminal preparation must reach its scheduling boundary").unwrap();
    }
    pub(super) fn resume(mut self){if let Some(resume)=self.resume.take(){let _=resume.send(());}}
}
impl Drop for Barrier {
    fn drop(&mut self){
        let mut slot=slot().lock().unwrap();if slot.as_ref().is_some_and(|entry|entry.project==self.project){slot.take();}drop(slot);
        if let Some(resume)=self.resume.take(){let _=resume.send(());}
    }
}
pub(in crate::services::projects) async fn after_terminal_prepare(project:&str){
    let entry={let mut slot=slot().lock().unwrap();if slot.as_ref().is_some_and(|entry|entry.project==project){slot.take()}else{None}};
    if let Some(entry)=entry{let _=entry.reached.send(());let _=entry.resume.await;}
}
pub(crate) async fn after_lethal_capture(ship:i64){after_terminal_prepare(&format!("loss:{ship}")).await;}

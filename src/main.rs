use albox_launcher::{controller, debug, dispatcher, MainWindow};
use slint::ComponentHandle;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

fn main() -> Result<(), slint::PlatformError> {
    match std::env::var("SLINT_BACKEND") {
        Ok(request) if request.contains("software") => println!(
            "LAUNCHER_RENDERER_REQUEST software reason={}",
            std::env::var("ALBOX_SOFTWARE_REASON").unwrap_or_else(|_| "unspecified".into())
        ),
        Ok(request) => println!("LAUNCHER_RENDERER_REQUEST {request}"),
        Err(_) => println!("LAUNCHER_RENDERER_REQUEST gl-first"),
    }
    let window = MainWindow::new()?;
    let weak = window.as_weak();
    let (updates, receiver) = std::sync::mpsc::sync_channel(64);
    let receiver = Arc::new(Mutex::new(receiver));
    let scheduled = Arc::new(AtomicBool::new(false));
    let commands = dispatcher::spawn("/run/albox/ipc-broker.sock".into(), None, move |update| {
        controller::deliver_update(&updates, &receiver, &scheduled, &weak, update);
    });
    let handles = controller::wire_window(&window, commands);
    debug::install_frame_notifier(&window, handles.debug.frames.clone());
    controller::install_ui_handles(handles);
    window.run()
}

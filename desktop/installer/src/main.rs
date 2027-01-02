// Lumen Setup: installs the Lumen desktop app for the current user, and removes it again.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod files;
mod payload;
mod running;
mod screen;
mod setup;
mod system;

use std::sync::Arc;
use std::time::Instant;

use egui_winit::accesskit_winit;
use lumen_kit::gfx::Gpu;
use lumen_kit::ui::shell::{self, Shell};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

use screen::Screen;
use setup::Plan;

enum UserEvent {
    Access(accesskit_winit::Event),
    /// The work moved on; draw again.
    Wake,
}

impl From<accesskit_winit::Event> for UserEvent {
    fn from(event: accesskit_winit::Event) -> UserEvent {
        UserEvent::Access(event)
    }
}

struct App {
    gpu: Arc<Gpu>,
    proxy: EventLoopProxy<UserEvent>,
    screen: Screen,
    shell: Option<Shell>,
}

impl App {
    fn draw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(shell) = self.shell.as_mut() else { return };
        // Only the light behind the mark moved on.
        if shell.draw_again(None) {
            return;
        }
        let screen = &mut self.screen;
        let window = Arc::clone(&shell.window);
        shell.draw(None, |ui| screen.ui(ui, &window));
        if screen.close {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_some() {
            return;
        }
        let size = LogicalSize::new(540.0, 380.0);
        let mut attributes = Window::default_attributes()
            .with_title(self.screen.title())
            .with_inner_size(size)
            .with_resizable(false)
            .with_enabled_buttons(winit::window::WindowButtons::MINIMIZE | winit::window::WindowButtons::CLOSE);
        if let Some(monitor) = event_loop.primary_monitor() {
            let scale = monitor.scale_factor();
            let (width, height) = (size.width * scale, size.height * scale);
            let area = monitor.size();
            let origin = monitor.position();
            attributes = attributes.with_position(PhysicalPosition::new(
                origin.x + ((area.width as f64 - width) / 2.0).max(0.0) as i32,
                origin.y + ((area.height as f64 - height) / 2.0).max(0.0) as i32,
            ));
        }
        match Shell::new(event_loop, &self.gpu, attributes, self.proxy.clone()) {
            Ok(shell) => {
                self.shell = Some(shell);
                // A hidden window gets no paint messages: the first frame is drawn now, and shows it.
                self.draw(event_loop);
            }
            Err(error) => {
                system::show_error(&format!("PhoneDeskSync Setup couldn't open its window.\n\n{error}"));
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(shell) = self.shell.as_mut() else { return };
        match event {
            UserEvent::Access(event) => {
                if shell.on_access(event.window_event) {
                    shell.window.request_redraw();
                }
            }
            UserEvent::Wake => shell.redraw(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            // Files are being changed: the window stays until they are done.
            WindowEvent::CloseRequested if !self.screen.busy() => event_loop.exit(),
            WindowEvent::CloseRequested => {}
            WindowEvent::RedrawRequested => self.draw(event_loop),
            event => {
                if let Some(shell) = self.shell.as_mut() {
                    if shell.on_event(&event) {
                        shell.window.request_redraw();
                    }
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(shell) = self.shell.as_ref() else { return };
        event_loop.set_control_flow(match shell.due() {
            Some(at) if at <= Instant::now() => {
                shell.window.request_redraw();
                ControlFlow::Wait
            }
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }
}

fn main() {
    if system::another_setup_is_open() {
        if !system::show_other_setup() {
            system::show_note("PhoneDeskSync Setup is already open.");
        }
        return;
    }
    // Work from the temp folder, so this process does not hold the install folder open.
    let _ = std::env::set_current_dir(std::env::temp_dir());
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let gpu = match Gpu::new() {
        Ok(gpu) => gpu,
        Err(error) => {
            system::show_error(&format!("PhoneDeskSync Setup couldn't start its window.\n\n{error}"));
            return;
        }
    };
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            system::show_error(&format!("PhoneDeskSync Setup couldn't start.\n\n{error}"));
            return;
        }
    };
    let proxy = event_loop.create_proxy();
    let wake_proxy = proxy.clone();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = wake_proxy.send_event(UserEvent::Wake);
    });
    let plan = Plan::from_args();
    shell::set_amoled(plan.amoled);
    let screen = Screen::new(Arc::new(plan), wake);
    let mut app = App { gpu, proxy, screen, shell: None };
    if let Err(error) = event_loop.run_app(&mut app) {
        system::show_error(&format!("PhoneDeskSync Setup stopped.\n\n{error}"));
    }
    app.screen.leave();
}

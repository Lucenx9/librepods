//! Single-instance guard.
//!
//! Two LibrePods processes would both open an AACP connection to the same
//! AirPods and fight over audio profiles. The first instance owns a well-known
//! name on the session bus; a second instance asks it to show its window and
//! exits.

use crate::ui::messages::BluetoothUIMessage;
use dbus::blocking::Connection;
use dbus::blocking::stdintf::org_freedesktop_dbus::RequestNameReply;
use dbus::channel::{MatchingReceiver, Sender};
use dbus::message::{MatchRule, MessageType};
use log::{debug, info, warn};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

const BUS_NAME: &str = "me.kavishdevar.librepods";
const OBJECT_PATH: &str = "/me/kavishdevar/librepods";
const INTERFACE: &str = "me.kavishdevar.librepods.App";

pub enum Instance {
    /// This process is the first instance and owns the bus name.
    Primary(Connection),
    /// Another instance is already running.
    Secondary,
    /// The session bus is unavailable; run without the guard.
    Unguarded,
}

pub fn acquire() -> Instance {
    let conn = match Connection::new_session() {
        Ok(conn) => conn,
        Err(e) => {
            warn!("Session bus unavailable, single-instance check disabled: {}", e);
            return Instance::Unguarded;
        }
    };
    match conn.request_name(BUS_NAME, false, false, true) {
        Ok(RequestNameReply::PrimaryOwner) | Ok(RequestNameReply::AlreadyOwner) => {
            Instance::Primary(conn)
        }
        Ok(_) => Instance::Secondary,
        Err(e) => {
            warn!("Could not request bus name {}, single-instance check disabled: {}", BUS_NAME, e);
            Instance::Unguarded
        }
    }
}

/// Asks the running instance to open or focus its main window.
pub fn activate_running_instance() {
    let result = Connection::new_session().and_then(|conn| {
        conn.with_proxy(BUS_NAME, OBJECT_PATH, Duration::from_secs(2))
            .method_call::<(), _, _, _>(INTERFACE, "Activate", ())
    });
    if let Err(e) = result {
        warn!("Failed to activate the running instance: {}", e);
    }
}

/// Serves `Activate` calls from later instances on a background thread.
pub fn serve(conn: Connection, ui_tx: UnboundedSender<BluetoothUIMessage>) {
    std::thread::spawn(move || {
        conn.start_receive(
            MatchRule::new_method_call(),
            Box::new(move |msg, conn| {
                if msg.msg_type() != MessageType::MethodCall {
                    return true;
                }
                let is_activate = msg.interface().as_deref() == Some(INTERFACE)
                    && msg.member().as_deref() == Some("Activate");
                let reply = if is_activate {
                    info!("Another instance was started, opening the main window");
                    let _ = ui_tx.send(BluetoothUIMessage::OpenWindow);
                    msg.method_return()
                } else {
                    debug!("Unknown method call on {}: {:?}", BUS_NAME, msg.member());
                    msg.error(
                        &"org.freedesktop.DBus.Error.UnknownMethod".into(),
                        c"Unknown method",
                    )
                };
                let _ = conn.send(reply);
                true
            }),
        );
        loop {
            if let Err(e) = conn.process(Duration::from_secs(1)) {
                warn!("Single-instance D-Bus loop stopped: {}", e);
                break;
            }
        }
    });
}

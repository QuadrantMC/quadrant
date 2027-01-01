use quadrant_core::{
    Result,
    events::HostEvent,
    give_up::GiveUp,
    modpacks,
    ports::{EventSink, SettingsStore},
    settings::Values,
};
use serde_json::Value;
use std::{cell::RefCell, env, path::PathBuf};

#[derive(Default)]
struct MemoryStore(RefCell<Values>);

impl SettingsStore for MemoryStore {
    fn get_value(&self, key: &str) -> Result<Option<Value>> {
        Ok(self.0.borrow().get(key).cloned())
    }

    fn entries(&self) -> Result<Values> {
        Ok(self.0.borrow().clone())
    }

    fn edit(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
        change(&mut self.0.borrow_mut());
        Ok(())
    }
}

struct LoggingEvents;

impl EventSink for LoggingEvents {
    fn publish(&self, event: HostEvent) {
        println!("{event:?}");
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    if args.len() < 3 {
        eprintln!(
            "usage: cargo run -p quadrant-core --example smoke -- <mc-folder> <list|apply|export> [modpack]"
        );
        std::process::exit(1);
    }

    let mc_folder = PathBuf::from(&args[1]);
    let command = &args[2];
    let store = MemoryStore::default();
    store.initialize()?;
    let events = LoggingEvents;

    match command.as_str() {
        "list" => {
            for modpack in modpacks::get_modpacks(&mc_folder, false).await? {
                println!(
                    "{} {} {}",
                    modpack.name, modpack.version, modpack.mod_loader
                );
            }
        }
        "apply" => {
            let name = args.get(3).expect("modpack name required for apply");
            modpacks::apply_modpack(&mc_folder, name)?;
            println!("applied {name}");
        }
        "export" => {
            let name = args.get(3).expect("modpack name required for export");
            let target = mc_folder.join(format!("{name}.quadrantExport.zip"));
            modpacks::export::export_modpack_to(
                &mc_folder,
                name,
                &target,
                Default::default(),
                &GiveUp::default(),
                &events,
            )?;
            println!("{}", target.display());
        }
        other => {
            eprintln!("unsupported command: {other}");
            std::process::exit(1);
        }
    }

    Ok(())
}

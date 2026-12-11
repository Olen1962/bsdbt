mod audio;
mod bluetooth;
mod config;
mod device;
mod sdp;
mod sound;
mod system;
mod theme;

use gtk::prelude::*;
use gtk::{
    gdk, gio, glib, Align, Application, ApplicationWindow, Box as GtkBox, Button, ButtonsType,
    Dialog, DialogFlags, Entry, Frame, Label, ListBox, ListBoxRow, MessageDialog, MessageType,
    Orientation, RadioButton, ResponseType, ScrolledWindow, SelectionMode, SizeGroup,
    SizeGroupMode, WindowPosition,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use device::BluetoothDevice;

type DeviceStore = Rc<RefCell<Vec<BluetoothDevice>>>;

#[derive(Clone)]
struct Ui {
    window: ApplicationWindow,
    status: Label,
    refresh: Button,
    scan: Button,
    pair: Button,
    services: Button,
    disconnect: Button,
    audio_on: Button,
    audio_off: Button,
    quit: Button,
    adapter_list: GtkBox,
    connected_list: ListBox,
    paired_list: ListBox,
    found_list: ListBox,
}

impl Ui {
    fn set_status(&self, text: &str, error: bool) {
        self.status.set_text(text);
        let context = self.status.style_context();
        if error {
            context.add_class("error");
        } else {
            context.remove_class("error");
        }
    }
}

#[derive(Clone, Default)]
struct State {
    adapter: Rc<RefCell<Option<String>>>,
    connected: DeviceStore,
    paired: DeviceStore,
    found: DeviceStore,
    selected: Rc<RefCell<Option<BluetoothDevice>>>,
    busy: Rc<Cell<bool>>,
    syncing: Rc<Cell<bool>>,
    quitting: Rc<Cell<bool>>,
    config: Rc<RefCell<config::Config>>,
}

fn clear_children(container: &impl IsA<gtk::Container>) {
    for child in container.children() {
        container.remove(&child);
    }
}

fn update_buttons(ui: &Ui, state: &State) {
    let idle = !state.busy.get();
    let has_adapter = state.adapter.borrow().is_some();
    let selected = state.selected.borrow().clone();
    let has_device = selected.is_some();
    // "Conhecido" = ligado (ACL aberta) ou já emparelhado; só estes se ligam sem procurar.
    let known = selected.as_ref().map_or(false, |d| {
        d.connected || state.paired.borrow().iter().any(|p| same_address(p, d))
    });

    ui.adapter_list.set_sensitive(idle);
    ui.connected_list.set_sensitive(idle);
    ui.paired_list.set_sensitive(idle);
    ui.found_list.set_sensitive(idle);
    ui.refresh.set_sensitive(idle);
    ui.scan.set_sensitive(idle && has_adapter);
    ui.pair.set_sensitive(idle && has_adapter && has_device);
    ui.services.set_sensitive(idle && has_device);
    ui.disconnect.set_sensitive(idle && has_adapter && known);
    ui.audio_on.set_sensitive(idle && has_adapter && known);
    ui.audio_off.set_sensitive(idle && has_device);
    ui.quit.set_sensitive(idle);
}

/// Guarda a configuração no ficheiro do utilizador (saída/dispositivo padrão, PIN, etc.).
fn persist_config(state: &State) {
    if let Err(e) = config::save(&state.config.borrow()) {
        eprintln!("Não foi possível guardar a configuração: {e}");
    }
}

fn set_busy(ui: &Ui, state: &State, busy: bool) {
    state.busy.set(busy);
    if let Some(gdk_window) = ui.window.window() {
        let cursor = if busy {
            gdk::Cursor::for_display(&ui.window.display(), gdk::CursorType::Watch)
        } else {
            None
        };
        gdk_window.set_cursor(cursor.as_ref());
    }
    update_buttons(ui, state);
}

fn run_task<T, J, D>(ui: &Ui, state: &State, message: &str, job: J, done: D)
where
    T: Send + 'static,
    J: FnOnce() -> Result<T, String> + Send + 'static,
    D: FnOnce(&Ui, &State, Result<T, String>) + 'static,
{
    set_busy(ui, state, true);
    if !message.is_empty() {
        ui.set_status(message, false);
    }
    let ui = ui.clone();
    let state = state.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(job)
            .await
            .unwrap_or_else(|_| Err("A tarefa terminou inesperadamente.".to_string()));
        set_busy(&ui, &state, false);
        done(&ui, &state, result);
    });
}

fn device_row(device: &BluetoothDevice) -> ListBoxRow {
    let label = Label::new(Some(&format!("{}\n{}", device.name, device.address)));
    label.set_xalign(0.0);
    label.set_yalign(0.5);
    label.set_halign(Align::Start);
    label.set_margin_top(6);
    label.set_margin_bottom(6);
    label.set_margin_start(8);
    let row = ListBoxRow::new();
    row.add(&label);
    row
}

fn selected_in(list: &ListBox, store: &DeviceStore) -> Option<BluetoothDevice> {
    let row = list.selected_row()?;
    let index = usize::try_from(row.index()).ok()?;
    store.borrow().get(index).cloned()
}

fn sync_selection(ui: &Ui, state: &State) {
    let device = selected_in(&ui.connected_list, &state.connected)
        .or_else(|| selected_in(&ui.paired_list, &state.paired))
        .or_else(|| selected_in(&ui.found_list, &state.found));
    *state.selected.borrow_mut() = device;
    update_buttons(ui, state);
}

fn show_in(
    ui: &Ui,
    state: &State,
    list: &ListBox,
    others: &[&ListBox],
    store: &DeviceStore,
    devices: Vec<BluetoothDevice>,
    keep: Option<&str>,
) {
    state.syncing.set(true);
    clear_children(list);
    for device in &devices {
        list.add(&device_row(device));
    }
    list.show_all();
    let position = keep.and_then(|address| {
        devices
            .iter()
            .position(|device| device.address.eq_ignore_ascii_case(address))
    });
    *store.borrow_mut() = devices;
    if let Some(row) = position.and_then(|index| list.row_at_index(index as i32)) {
        for other in others {
            other.unselect_all();
        }
        list.select_row(Some(&row));
    }
    state.syncing.set(false);
    sync_selection(ui, state);
}

fn show_connected(ui: &Ui, state: &State, devices: Vec<BluetoothDevice>, keep: Option<&str>) {
    show_in(
        ui,
        state,
        &ui.connected_list,
        &[&ui.paired_list, &ui.found_list],
        &state.connected,
        devices,
        keep,
    );
}

fn show_paired(ui: &Ui, state: &State, devices: Vec<BluetoothDevice>, keep: Option<&str>) {
    show_in(
        ui,
        state,
        &ui.paired_list,
        &[&ui.connected_list, &ui.found_list],
        &state.paired,
        devices,
        keep,
    );
}

fn show_found(ui: &Ui, state: &State, devices: Vec<BluetoothDevice>, keep: Option<&str>) {
    show_in(
        ui,
        state,
        &ui.found_list,
        &[&ui.connected_list, &ui.paired_list],
        &state.found,
        devices,
        keep,
    );
}

/// Dispositivos emparelhados (guardados na configuração) que não têm ACL aberta.
fn paired_devices(state: &State) -> Vec<BluetoothDevice> {
    let connected = state.connected.borrow();
    let config = state.config.borrow();
    config
        .paired
        .iter()
        .filter(|p| !connected.iter().any(|c| c.address.eq_ignore_ascii_case(&p.address)))
        .map(|p| BluetoothDevice::new(p.name.clone(), p.address.clone()))
        .collect()
}

/// Reconstrói a lista de emparelhados, mantendo a seleção atual quando possível.
fn refresh_paired(ui: &Ui, state: &State) {
    let keep = state.selected.borrow().as_ref().map(|d| d.address.clone());
    let devices = paired_devices(state);
    show_paired(ui, state, devices, keep.as_deref());
}

/// Volta a consultar as ligações ACL abertas, sem mexer na barra de estado.
fn reload_connections(ui: &Ui, state: &State) {
    let Some(adapter) = state.adapter.borrow().clone() else {
        return;
    };
    let adapter_job = adapter.clone();
    run_task(
        ui,
        state,
        "",
        move || bluetooth::list_connected_devices(&adapter_job),
        move |ui, state, result| {
            if state.adapter.borrow().as_deref() != Some(adapter.as_str()) {
                return;
            }
            if let Ok(devices) = result {
                let keep = state.selected.borrow().as_ref().map(|d| d.address.clone());
                show_connected(ui, state, devices, keep.as_deref());
                refresh_paired(ui, state);
            }
        },
    );
}

fn same_address(a: &BluetoothDevice, b: &BluetoothDevice) -> bool {
    a.address.eq_ignore_ascii_case(&b.address)
}

fn show_info(ui: &Ui, title: &str, text: &str) {
    let dialog = MessageDialog::new(
        Some(&ui.window),
        DialogFlags::MODAL,
        MessageType::Info,
        ButtonsType::Close,
        title,
    );
    dialog.set_secondary_text(Some(text));
    dialog.connect_response(|dialog, _| dialog.close());
    dialog.show();
}

fn refresh_adapters(ui: &Ui, state: &State) {
    let previous = state.adapter.borrow().clone();
    clear_children(&ui.adapter_list);
    *state.adapter.borrow_mut() = None;
    show_connected(ui, state, Vec::new(), None);
    show_paired(ui, state, Vec::new(), None);
    show_found(ui, state, Vec::new(), None);
    run_task(
        ui,
        state,
        "Bluetooth: a procurar adaptadores...",
        bluetooth::list_adapters,
        move |ui, state, result| match result {
            Ok(adapters) if adapters.is_empty() => ui.set_status(
                "Bluetooth: nenhum adaptador detetado (verifique ng_ubt e o servico bluetooth).",
                true,
            ),
            Ok(adapters) => build_adapter_buttons(ui, state, &adapters, previous),
            Err(error) => ui.set_status(&format!("Erro: {}", error), true),
        },
    );
}

fn build_adapter_buttons(ui: &Ui, state: &State, adapters: &[String], previous: Option<String>) {
    let desired = previous
        .filter(|name| adapters.contains(name))
        .or_else(|| adapters.first().cloned());
    let mut group: Option<RadioButton> = None;
    let mut chosen: Option<RadioButton> = None;
    for name in adapters {
        let radio = match &group {
            Some(first) => RadioButton::with_label_from_widget(first, name),
            None => RadioButton::with_label(name),
        };
        if group.is_none() {
            group = Some(radio.clone());
        }
        {
            let ui = ui.clone();
            let state = state.clone();
            let name = name.clone();
            radio.connect_toggled(move |button| {
                if button.is_active() {
                    select_adapter(&ui, &state, &name);
                }
            });
        }
        ui.adapter_list.pack_start(&radio, false, false, 0);
        if desired.as_deref() == Some(name.as_str()) {
            chosen = Some(radio.clone());
        }
    }
    ui.adapter_list.show_all();
    if let (Some(radio), Some(name)) = (chosen, desired) {
        if radio.is_active() {
            select_adapter(ui, state, &name);
        } else {
            radio.set_active(true);
        }
    }
}

fn select_adapter(ui: &Ui, state: &State, name: &str) {
    if state.adapter.borrow().as_deref() == Some(name) {
        return;
    }
    *state.adapter.borrow_mut() = Some(name.to_string());
    show_connected(ui, state, Vec::new(), None);
    show_paired(ui, state, Vec::new(), None);
    show_found(ui, state, Vec::new(), None);

    let adapter = name.to_string();
    let adapter_job = adapter.clone();

    run_task(
        ui,
        state,
        &format!("Bluetooth: a consultar ligacoes de {}...", adapter),
        move || bluetooth::list_connected_devices(&adapter_job),
        move |ui, state, result| {
            if state.adapter.borrow().as_deref() != Some(adapter.as_str()) {
                return;
            }
            match result {
                Ok(devices) => {
                    let count = devices.len();
                    show_connected(ui, state, devices, None);
                    refresh_paired(ui, state);
                    ui.set_status(
                        &format!(
                            "Bluetooth: {} ligacao(oes) ACL aberta(s) em {}.",
                            count, adapter
                        ),
                        false,
                    );
                }
                Err(error) => {
                    ui.set_status(&format!("Erro ao consultar ligacoes: {}", error), true)
                }
            }
        },
    );
}

fn start_scan(ui: &Ui, state: &State) {
    let Some(adapter) = state.adapter.borrow().clone() else {
        ui.set_status("Bluetooth: selecione um adaptador.", true);
        return;
    };
    let adapter_job = adapter.clone();
    run_task(
        ui,
        state,
        &format!("Bluetooth: a pesquisar atraves de {}...", adapter),
        move || bluetooth::scan_devices(&adapter_job),
        move |ui, state, result| {
            if state.adapter.borrow().as_deref() != Some(adapter.as_str()) {
                return;
            }
            match result {
                Ok(mut found) => {
                    let connected = state.connected.borrow().clone();
                    let paired = state.paired.borrow().clone();
                    found.retain(|device| {
                        !connected.iter().any(|c| same_address(c, device))
                            && !paired.iter().any(|p| same_address(p, device))
                    });
                    let count = found.len();
                    show_found(ui, state, found, None);
                    if count == 0 {
                        ui.set_status("Bluetooth: nenhum dispositivo novo encontrado.", false);
                    } else {
                        ui.set_status(
                            &format!(
                                "Bluetooth: {} dispositivo(s) encontrado(s) atraves de {}. Selecione um dispositivo.",
                                count, adapter
                            ),
                            false,
                        );
                    }
                }
                Err(error) => ui.set_status(&format!("Erro na pesquisa: {}", error), true),
            }
        },
    );
}

fn start_pair(ui: &Ui, state: &State) {
    let adapter = state.adapter.borrow().clone();
    let device = state.selected.borrow().clone();
    let (Some(adapter), Some(device)) = (adapter, device) else {
        ui.set_status("Bluetooth: selecione um adaptador e um dispositivo.", true);
        return;
    };
    let paired = device.clone().with_connected(true);
    let adapter_job = adapter.clone();
    let job_address = device.address.clone();
    let job_name = device.name.clone();
    let config_pin = state.config.borrow().pin.clone();
    run_task(
        ui,
        state,
        &format!("Bluetooth: a emparelhar com {}...", device.display_name()),
        move || bluetooth::pair_device(&adapter_job, &job_address, &job_name, config_pin.as_deref()),
        move |ui, state, result| {
            if state.adapter.borrow().as_deref() != Some(adapter.as_str()) {
                return;
            }
            match result {
                Ok(message) => {
                    let mut found = state.found.borrow().clone();
                    found.retain(|d| !same_address(d, &paired));
                    let mut connected = state.connected.borrow().clone();
                    connected.retain(|d| !same_address(d, &paired));
                    connected.push(paired.clone());
                    {
                        let mut cfg = state.config.borrow_mut();
                        cfg.bluetooth_name = Some(paired.name.clone());
                        cfg.output = Some(format!("bt:{}", paired.address));
                        cfg.add_paired(&paired.name, &paired.address);
                    }
                    persist_config(state);
                    show_found(ui, state, found, None);
                    show_connected(ui, state, connected, Some(&paired.address));
                    refresh_paired(ui, state);
                    ui.set_status(&format!("Bluetooth: {}", message), false);
                }
                Err(error) => ui.set_status(&error, true),
            }
        },
    );
}

fn start_disconnect(ui: &Ui, state: &State) {
    let adapter = state.adapter.borrow().clone();
    let device = state.selected.borrow().clone();
    let (Some(adapter), Some(device)) = (adapter, device) else {
        ui.set_status("Bluetooth: selecione um adaptador e um dispositivo.", true);
        return;
    };
    let address = device.address.clone();
    let adapter_job = adapter.clone();
    run_task(
        ui,
        state,
        &format!(
            "Bluetooth: a desligar {} e a eliminar a chave de emparelhamento...",
            device.display_name()
        ),
        move || {
            // O som volta às colunas, depois desliga-se a ACL e esquece-se a chave.
            let _ = audio::stop(&address);
            let disconnected = bluetooth::disconnect_device(&adapter_job, &address)?;
            let forgotten = bluetooth::forget_pairing(&address)?;
            Ok(format!("{disconnected} {forgotten}"))
        },
        move |ui, state, result| match result {
            Ok(message) => {
                let mut connected = state.connected.borrow().clone();
                connected.retain(|d| !same_address(d, &device));
                state.config.borrow_mut().remove_paired(&device.address);
                persist_config(state);
                // show_connected já volta a sincronizar a seleção e os botões.
                show_connected(ui, state, connected, None);
                refresh_paired(ui, state);
                ui.set_status(&format!("Bluetooth: {}", message), false);
            }
            Err(error) => ui.set_status(&error, true),
        },
    );
}

fn browse_services(ui: &Ui, state: &State) {
    let Some(device) = state.selected.borrow().clone() else {
        return;
    };
    let address = device.address.clone();
    let title = device.display_name();
    run_task(
        ui,
        state,
        &format!("Bluetooth: a consultar servicos de {}...", title),
        move || sdp::browse_services(&address),
        move |ui, _state, result| match result {
            Ok(services) => {
                ui.set_status("Bluetooth: servicos SDP obtidos.", false);
                show_info(ui, &title, &sdp::describe(&services));
            }
            Err(error) => ui.set_status(&format!("Erro SDP: {}", error), true),
        },
    );
}

/// Pergunta ao utilizador qual a saída de som a usar e aplica a escolha.
fn audio_on(ui: &Ui, state: &State) {
    let Some(device) = state.selected.borrow().clone() else {
        return;
    };
    let outputs = sound::snapshot()
        .map(|snapshot| snapshot.outputs)
        .unwrap_or_default();
    choose_output(ui, state, &device, outputs);
}

/// Diálogo de escolha da saída de som. Por omissão ficam selecionados os
/// auriculares Bluetooth; as saídas de hardware são alternativas.
fn choose_output(
    ui: &Ui,
    state: &State,
    device: &BluetoothDevice,
    outputs: Vec<sound::HardwareOutput>,
) {
    let dialog = Dialog::with_buttons(
        Some("Saída de som"),
        Some(&ui.window),
        DialogFlags::MODAL,
        &[("Cancelar", ResponseType::Cancel), ("OK", ResponseType::Accept)],
    );
    dialog.set_default_response(ResponseType::Accept);

    let content = dialog.content_area();
    content.set_spacing(8);
    content.set_margin_top(12);
    content.set_margin_bottom(8);
    content.set_margin_start(12);
    content.set_margin_end(12);

    let info = Label::new(Some("Selecione a saída de som a utilizar:"));
    info.set_xalign(0.0);
    content.pack_start(&info, false, false, 0);

    // None = auriculares Bluetooth (opção por omissão); Some(n) = pcmN
    let bluetooth_radio =
        RadioButton::with_label(&format!("Auriculares Bluetooth: {}", device.name));
    content.pack_start(&bluetooth_radio, false, false, 0);
    let mut choices: Vec<(RadioButton, Option<u32>)> = vec![(bluetooth_radio.clone(), None)];

    for output in &outputs {
        let radio = RadioButton::with_label_from_widget(
            &bluetooth_radio,
            &format!("pcm{}: {}", output.unit, output.label),
        );
        content.pack_start(&radio, false, false, 0);
        choices.push((radio, Some(output.unit)));
    }
    bluetooth_radio.set_active(true);
    content.show_all();

    let ui = ui.clone();
    let state = state.clone();
    let adapter = state.adapter.borrow().clone();
    let device = device.clone();
    dialog.connect_response(move |dialog, response| {
        let unit: Option<u32> = choices
            .iter()
            .find(|(radio, _)| radio.is_active())
            .and_then(|(_, unit)| *unit);
        dialog.close();

        match (response, unit) {
            (ResponseType::Accept, None) => {
                let adapter = adapter.clone();
                let address = device.address.clone();
                let device_name = device.name.clone();
                {
                    let mut cfg = state.config.borrow_mut();
                    cfg.bluetooth_name = Some(device_name.clone());
                    cfg.output = Some(format!("bt:{}", address));
                }
                persist_config(&state);
                run_task(
                    &ui,
                    &state,
                    &format!("Bluetooth: a ligar o audio a {}...", device.display_name()),
                    move || audio::start(adapter.as_deref(), &address),
                    move |ui, state, result| match result {
                        Ok(message) => {
                            reload_connections(ui, state);
                            let has_warning = message.contains("Aviso:");
                            if has_warning {
                                ui.set_status(&format!("Bluetooth: {}", message), true);
                            } else {
                                ui.set_status(
                                    &format!(
                                        "Saída de som: auriculares Bluetooth ({}) em /dev/{}.",
                                        device_name,
                                        audio::DSP_DEVICE
                                    ),
                                    false,
                                );
                            }
                        }
                        Err(error) => ui.set_status(&format!("Erro de audio: {}", error), true),
                    },
                );
            }
            (ResponseType::Accept, Some(unit)) => {
                {
                    let mut cfg = state.config.borrow_mut();
                    cfg.output = Some(format!("hw:{}", unit));
                }
                persist_config(&state);
                run_task(
                    &ui,
                    &state,
                    &format!("A mudar a saída de som para pcm{}...", unit),
                    move || sound::activate_hardware(unit),
                    move |ui, _state, result| match result {
                        Ok(_) => ui.set_status(
                            &format!(
                                "Saída de som: pcm{} (o áudio Bluetooth foi desligado).",
                                unit
                            ),
                            false,
                        ),
                        Err(error) => ui.set_status(&format!("Erro de audio: {}", error), true),
                    },
                );
            }
            _ => ui.set_status("Seleção de saída de som cancelada.", false),
        }
    });
    dialog.show();
}

fn audio_off(ui: &Ui, state: &State) {
    let Some(device) = state.selected.borrow().clone() else {
        return;
    };
    let address = device.address.clone();
    run_task(
        ui,
        state,
        "Bluetooth: a desligar o audio...",
        move || audio::stop(&address),
        move |ui, _state, result| match result {
            Ok(message) => ui.set_status(&format!("Bluetooth: {}", message), false),
            Err(error) => ui.set_status(&format!("Erro de audio: {}", error), true),
        },
    );
}

/// Quit: pergunta se mantém a ligação (o virtual_oss corre em segundo plano
/// e continua depois de a aplicação fechar) ou se pára tudo.
fn quit_app(ui: &Ui, state: &State) {
    let dialog = MessageDialog::new(
        Some(&ui.window),
        DialogFlags::MODAL,
        MessageType::Question,
        ButtonsType::None,
        "Sair do BSD Bluetooth Manager",
    );
    dialog.set_secondary_text(Some(
        "Manter ligação: a aplicação fecha e os auriculares continuam a tocar.\n\
         Parar tudo: o áudio Bluetooth e as ligações terminam e o som volta às colunas.",
    ));
    dialog.add_button("Cancelar", ResponseType::Cancel);
    dialog.add_button("Manter ligação e fechar", ResponseType::Other(1));
    dialog.add_button("Parar tudo e fechar", ResponseType::Other(2));

    let ui = ui.clone();
    let state = state.clone();
    dialog.connect_response(move |dialog, response| {
        dialog.close();
        match response {
            ResponseType::Other(1) => {
                state.quitting.set(true);
                ui.window.close();
            }
            ResponseType::Other(2) => {
                let adapter = state.adapter.borrow().clone();
                run_task(
                    &ui,
                    &state,
                    "A parar o áudio Bluetooth e as ligações...",
                    move || audio::stop_all(adapter.as_deref()),
                    move |ui, state, result| match result {
                        Ok(_) => {
                            state.quitting.set(true);
                            ui.window.close();
                        }
                        Err(error) => ui.set_status(&format!("Erro ao parar tudo: {}", error), true),
                    },
                );
            }
            _ => {}
        }
    });
    dialog.show();
}

fn connect_button(button: &Button, ui: &Ui, state: &State, action: fn(&Ui, &State)) {
    let ui = ui.clone();
    let state = state.clone();
    button.connect_clicked(move |_| action(&ui, &state));
}

fn connect_selection(ui: &Ui, state: &State, list: &ListBox, others: &[&ListBox]) {
    let ui = ui.clone();
    let state = state.clone();
    let others: Vec<ListBox> = others.iter().map(|list| (*list).clone()).collect();
    list.connect_row_selected(move |_, row| {
        if state.syncing.get() {
            return;
        }
        if row.is_some() {
            state.syncing.set(true);
            for other in &others {
                other.unselect_all();
            }
            state.syncing.set(false);
        }
        sync_selection(&ui, &state);
    });
}

fn list_panel(title: &str, list: &ListBox, expand: bool, min_height: i32) -> Frame {
    let frame = Frame::new(Some(title));
    frame.style_context().add_class("panel");
    frame.set_hexpand(true);
    frame.set_vexpand(expand);
    list.set_selection_mode(SelectionMode::Single);
    let scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroll.set_hexpand(true);
    scroll.set_vexpand(expand);
    scroll.set_min_content_height(min_height);
    scroll.add(list);
    frame.add(&scroll);
    frame
}

/// Linha com os botões à esquerda e a caixa respetiva à direita.
fn section(buttons: &[&Button], content: &impl IsA<gtk::Widget>, expand: bool) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 12);
    row.set_vexpand(expand);

    let column = GtkBox::new(Orientation::Vertical, 6);
    column.set_valign(Align::Start);
    for button in buttons {
        column.pack_start(*button, false, false, 0);
    }

    row.pack_start(&column, false, false, 0);
    row.pack_start(content, true, true, 0);
    row
}

fn build_ui(app: &Application) {
    theme::apply();
    // Ícone da janela (instalado por install.sh em share/icons/hicolor).
    gtk::Window::set_default_icon_name("bsdbt");
    let window = ApplicationWindow::new(app);
    window.set_title("BSD Bluetooth Manager");
    window.set_default_size(820, 720);
    window.set_position(WindowPosition::Center);

    let root = GtkBox::new(Orientation::Vertical, 12);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let header = Label::new(Some("Bluetooth Manager"));
    header.set_xalign(0.0);
    header.style_context().add_class("app-title");
    root.pack_start(&header, false, false, 0);

    let refresh = Button::with_label("Atualizar adaptadores");
    let scan = Button::with_label("Procurar dispositivos");
    let pair = Button::with_label("Emparelhar e ligar");
    let services = Button::with_label("Serviços");
    let disconnect = Button::with_label("Desligar e esquecer");
    let audio_on_button = Button::with_label("Ligar áudio");
    let audio_off_button = Button::with_label("Desligar áudio");
    let quit_button = Button::with_label("Sair");

    // Todos os botões com a mesma largura
    let sizes = SizeGroup::new(SizeGroupMode::Horizontal);
    for button in [
        &refresh,
        &scan,
        &pair,
        &services,
        &disconnect,
        &audio_on_button,
        &audio_off_button,
        &quit_button,
    ] {
        sizes.add_widget(button);
    }

    // Adaptadores  <-  Atualizar adaptadores
    let adapters_frame = Frame::new(Some("Adaptadores"));
    adapters_frame.style_context().add_class("panel");
    adapters_frame.set_hexpand(true);
    let adapter_box = GtkBox::new(Orientation::Vertical, 8);
    let adapter_info = Label::new(Some("Selecionar adaptador Bluetooth:"));
    adapter_info.set_xalign(0.0);
    let adapter_list = GtkBox::new(Orientation::Vertical, 6);
    adapter_list.set_hexpand(true);
    adapter_box.pack_start(&adapter_info, false, false, 0);
    adapter_box.pack_start(&adapter_list, false, false, 0);
    adapters_frame.add(&adapter_box);
    root.pack_start(&section(&[&refresh], &adapters_frame, false), false, true, 0);

    // Dispositivos ligados (ACL aberta) e emparelhados (conhecidos, sem ligação),
    // lado a lado  <-  Emparelhar, Serviços, Ligar/Desligar áudio
    let connected_list = ListBox::new();
    let connected_frame = list_panel("Ligados", &connected_list, false, 150);
    let paired_list = ListBox::new();
    let paired_frame = list_panel("Emparelhados", &paired_list, false, 150);
    let known_box = GtkBox::new(Orientation::Horizontal, 12);
    known_box.set_homogeneous(true);
    known_box.pack_start(&connected_frame, true, true, 0);
    known_box.pack_start(&paired_frame, true, true, 0);
    root.pack_start(
        &section(
            &[&pair, &services, &disconnect, &audio_on_button, &audio_off_button],
            &known_box,
            false,
        ),
        false,
        true,
        0,
    );

    // Dispositivos encontrados  <-  Procurar dispositivos
    let found_list = ListBox::new();
    let found_frame = list_panel("Dispositivos encontrados", &found_list, true, 120);
    root.pack_start(&section(&[&scan], &found_frame, true), true, true, 0);

    // Barra inferior: Quit + estado
    let status = Label::new(Some("Bluetooth: a iniciar..."));
    status.set_xalign(0.0);
    status.set_hexpand(true);
    status.set_line_wrap(true);
    status.style_context().add_class("status-bar");

    let bottom = GtkBox::new(Orientation::Horizontal, 12);
    bottom.pack_start(&quit_button, false, false, 0);
    bottom.pack_start(&status, true, true, 0);
    root.pack_end(&bottom, false, false, 0);

    let ui = Ui {
        window: window.clone(),
        status,
        refresh: refresh.clone(),
        scan: scan.clone(),
        pair: pair.clone(),
        services: services.clone(),
        disconnect: disconnect.clone(),
        audio_on: audio_on_button.clone(),
        audio_off: audio_off_button.clone(),
        quit: quit_button.clone(),
        adapter_list,
        connected_list: connected_list.clone(),
        paired_list: paired_list.clone(),
        found_list: found_list.clone(),
    };

    let state = State {
        config: Rc::new(RefCell::new(config::load())),
        ..State::default()
    };

    // Opção de PIN de emparelhamento (além da variável BSDBT_PIN).
    let pin_box = GtkBox::new(Orientation::Horizontal, 8);
    let pin_label = Label::new(Some("PIN de emparelhamento:"));
    pin_label.set_xalign(0.0);
    let pin_entry = Entry::new();
    pin_entry.set_text(&state.config.borrow().pin.clone().unwrap_or_default());
    pin_entry.set_hexpand(true);
    pin_entry.set_width_chars(16);
    let config_pin = state.config.clone();
    pin_entry.connect_changed(move |entry| {
        let text = entry.text().to_string();
        {
            let mut cfg = config_pin.borrow_mut();
            cfg.pin = if text.is_empty() { None } else { Some(text) };
        }
        let _ = config::save(&config_pin.borrow());
    });
    pin_box.pack_start(&pin_label, false, false, 0);
    pin_box.pack_start(&pin_entry, true, true, 0);
    adapter_box.pack_start(&pin_box, false, false, 0);

    connect_selection(&ui, &state, &connected_list, &[&paired_list, &found_list]);
    connect_selection(&ui, &state, &paired_list, &[&connected_list, &found_list]);
    connect_selection(&ui, &state, &found_list, &[&connected_list, &paired_list]);
    connect_button(&refresh, &ui, &state, refresh_adapters);
    connect_button(&scan, &ui, &state, start_scan);
    connect_button(&pair, &ui, &state, start_pair);
    connect_button(&services, &ui, &state, browse_services);
    connect_button(&disconnect, &ui, &state, start_disconnect);
    connect_button(&audio_on_button, &ui, &state, audio_on);
    connect_button(&audio_off_button, &ui, &state, audio_off);
    connect_button(&quit_button, &ui, &state, quit_app);

    {
        let ui = ui.clone();
        let state = state.clone();
        window.connect_delete_event(move |_, _| {
            if state.quitting.get() {
                return glib::Propagation::Proceed;
            }
            if !state.busy.get() {
                quit_app(&ui, &state);
            }
            glib::Propagation::Stop
        });
    }

    window.add(&root);
    window.show_all();

    update_buttons(&ui, &state);
    refresh_adapters(&ui, &state);
}

fn main() -> glib::ExitCode {
    system::preauth();
    let application = Application::new(Some("pt.freebsd.bsdbt"), gio::ApplicationFlags::NON_UNIQUE);
    application.connect_activate(build_ui);
    let code = application.run();
    system::shutdown();
    code
}
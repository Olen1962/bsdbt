#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothDevice {
    pub name: String,
    pub address: String,
    pub connected: bool,
}

impl BluetoothDevice {
    pub fn new(name: String, address: String) -> Self {
        Self {
            name,
            address,
            connected: false,
        }
    }

    pub fn with_connected(mut self, connected: bool) -> Self {
        self.connected = connected;
        self
    }

    pub fn display_name(&self) -> String {
        format!("{} ({})", self.name, self.address)
    }
}
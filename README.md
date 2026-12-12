# BSD Bluetooth Manager (bsdbt)

Gestor Bluetooth gráfico (GTK3) para FreeBSD, sobre o netgraph (`hccontrol`,
`ngctl`, `hcsecd`). Emparelha auriculares, abre a ligação ACL cifrada e
encaminha o som por A2DP através do `virtual_oss` e do PulseAudio.

## Funcionalidades

- Deteção de adaptadores e procura de dispositivos.
- Emparelhar e ligar (PIN configurável), listas de **Ligados**, **Emparelhados**
  e **Encontrados**.
- Ligar/desligar o áudio Bluetooth; ao desligar ou sair com "Parar tudo", o
  som volta às colunas.
- "Desligar e esquecer": termina a ACL e apaga a chave de emparelhamento.
- Consulta de serviços SDP (A2DP Sink, etc.).

## Requisitos

- FreeBSD com os módulos Bluetooth carregados (`ng_ubt`, `ng_hci`, `ng_l2cap`,
  `ng_btsocket`) e os serviços `hcsecd` e `sdpd`.
- `virtual_oss` (com backend Bluetooth) e PulseAudio (`pactl`).
- GTK 3, Rust (`cargo`).
- Um elevador de privilégios: `sudo`, `doas` ou `pkexec`.

## Compilar e instalar

```sh
cargo build --release
doas ./install.sh          # ou: sudo ./install.sh
doas ./install.sh uninstall
```

Instala o binário, o `bsdbt.desktop` e os ícones em `/usr/local`
(`PREFIX` e `DESTDIR` configuráveis).

## Configuração

Ficheiro `~/.config/bsdbt/config` (permissões 0600), chave=valor:

| Chave | Significado |
|---|---|
| `pin` | PIN de emparelhamento (1 a 16 dígitos) |
| `paired` | dispositivo emparelhado: `<mac>\|<nome>` (uma linha por dispositivo) |
| `output` | última saída: `hw:<unidade>` ou `bt:<mac>` |
| `bluetooth_name` | nome do último dispositivo Bluetooth |
| `auto_apply` | reservado (restaurar a saída ao iniciar; ainda não implementado) |
| `language` | reservado |

## Variáveis de ambiente

- `BSDBT_ELEVATE`: `pkexec`, `doas`, `sudo` ou `none` (por omissão, deteção automática).
- `BSDBT_PIN`: PIN usado quando não há `pin` na configuração (por omissão `0000`).
- `BSDBT_DEBUG`: mostra erros dos comandos `pactl` auxiliares.

## Notas técnicas

- A ACL precisa de cifragem (`write_encryption_mode 1`); sem ela muitos
  auriculares aceitam a ligação mas recusam o A2DP e o áudio fica parado.
- `/dev/bluetooth/<alias>` não é um ficheiro: é um nome interpretado pelo
  backend Bluetooth do `virtual_oss`, que resolve o alias em
  `/etc/bluetooth/hosts`.
- O volume inicial do sink "Bluetooth" é definido em `src/audio.rs`
  (`set-sink-volume`).

## Licença

BSD 2-Clause (ver ficheiro LICENSE).

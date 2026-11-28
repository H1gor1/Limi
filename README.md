# Limi

**Dois computadores. Um só mouse e teclado.**

<img src="assets/limi-brand.png" alt="Mascote do Limi, uma lagartixa" width="260">

Limi conecta computadores na rede local. A **Visão geral** concentra a conexão e quatro ações rápidas. Em **Minha mesa**, organize telas e computadores pareados. Use **Compartilhar** para copiar e colar, áudio e arquivos, e **Preferências** para mouse, teclado e ajustes deste computador.

| Recurso | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Ícone e menu do sistema | Bandeja com StatusNotifierItem | Área de notificação | Barra de menus |
| Pareamento, arquivos e área de transferência | Sim | Sim | Sim |
| Captura e injeção de mouse e teclado | Sim | — | — |
| Compartilhamento de áudio | PulseAudio ou PipeWire | — | — |

A bandeja do Linux usa StatusNotifierItem. Funciona nos painéis com suporte ao protocolo, como o KDE Plasma e os módulos de bandeja do Xfce, Cinnamon, MATE, LXQt e Waybar. No GNOME, ative a [extensão AppIndicator e KStatusNotifierItem](https://extensions.gnome.org/extension/615/appindicator-support/) se ela ainda não estiver habilitada. Em sessões sem um painel compatível, o menu **Ações** da janela mantém os atalhos disponíveis.

Pelo ícone do sistema, você pode abrir o Limi, pausar ou retomar o compartilhamento, recuperar mouse e teclado, adicionar um computador e sair. O ícone tem a silhueta branca do SVG enviado com um contorno escuro. A adaptação do macOS acompanha o tema da barra de menus.

## Executar

Use Rust 1.90 ou mais recente para compilar. Os dois computadores precisam estar na mesma rede. O Limi usa TCP 47821 para conexão e UDP 5353 para descoberta mDNS.

```sh
cargo run --release
```

Também é possível compilar com `cargo build --release` e executar `target/release/limi` no Linux ou macOS, ou `target\release\limi.exe` no Windows.

1. Abra **Adicionar computador** nos dois aparelhos. Use o IP mostrado na tela de pareamento se a descoberta automática falhar.
2. Compare o código de seis dígitos e confirme em ambos se forem iguais.
3. No Linux, organize os computadores em **Minha mesa**. A aba **Mouse e teclado** em **Preferências** informa se é preciso liberar acesso aos dispositivos de entrada e a `/dev/uinput` nos dois computadores. Pressione **Ctrl + Alt + F12** para recuperar o controle local.
4. Ajuste o compartilhamento na Visão geral ou na seção Compartilhar. Você pode enviar um arquivo pelo seletor ou soltá-lo na janela. No Linux, o seletor usa Zenity ou KDialog.

Pareamentos anteriores ao protocolo atual exigem novo pareamento nos dois computadores.

## Verificação

```sh
cargo test
cargo run --release -- --selftest
```

O autoteste cria uma subpasta exclusiva e verifica o pareamento criptografado, o roteamento de entrada simulado, a área de transferência e a transferência de arquivos. No Linux, `LIMI_SELFTEST_AUDIO=1` inclui teste PCM no servidor de áudio local.

- `src/core/` coordena sessões, foco, preferências e transferências.
- `src/input/` separa a estratégia de entrada do Linux da geometria de passagem entre telas.
- `src/proto.rs` define os comandos e o transporte Noise.
- `src/tray.rs` integra a bandeja nativa.
- `src/ui/` contém a visão geral, a navegação e os diálogos.

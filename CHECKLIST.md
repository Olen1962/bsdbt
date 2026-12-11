# bsdbt — Checklist de desenvolvimento e instalação
Objectivo: preparar o BSD Bluetooth Manager para utilização local no mybsd, mantendo a estabilidade da funcionalidade Bluetooth já alcançada.

###  1. Internacionalização (i18n)
- [ ] Inventariar todas as mensagens e textos apresentados pela aplicação.
- [ ] Definir o inglês como idioma de referência (msgid).
- [ ] Implementar suporte gettext no código Rust.
- [ ] Criar o catálogo de tradução pt_PT.po.
- [ ] Traduzir a interface para português europeu.
- [ ] Gerar os ficheiros binários .mo.
- [ ] Confirmar a selecção automática do idioma do sistema.
- [ ] Testar a aplicação em inglês e português.
- [ ] Verificar se todos os textos, mensagens de erro e diálogos estão traduzidos.

### 2. Revisão da interface
- [ ] Rever os textos, títulos e mensagens.
- [ ] Verificar alinhamentos, espaçamentos e dimensões dos elementos.
- [ ] Confirmar a apresentação correcta dos nomes dos dispositivos.
- [ ] Verificar a adaptação da interface aos diferentes idiomas.
- [ ] Corrigir eventuais problemas visuais identificados.

### 3. Ícone e integração XFCE
- [ ] Criar o ícone oficial do bsdbt.
- [ ] Preparar os formatos e dimensões necessários.
- [ ] Criar o ficheiro bsdbt.desktop.
- [ ] Definir nome, descrição, categoria e ícone da aplicação.
- [ ] Confirmar que aparece correctamente no menu de aplicações do XFCE.
- [ ] Testar o lançamento através do menu.

### 4. Instalação local
- [ ] Criar um Makefile.
- [ ] Definir o destino do executável: /usr/local/bin/bsdbt.
- [ ] Instalar o ícone no local apropriado.
- [ ] Instalar o ficheiro .desktop.
- [ ] Instalar os catálogos gettext em /usr/local/share/locale/.
- [ ] Implementar o alvo install.
- [ ] Implementar o alvo uninstall.
- [ ] Garantir que a desinstalação não elimina configurações pessoais.
- [ ] Verificar permissões e caminhos de instalação.

### 5. Testes após instalação
- [ ] Executar a aplicação através do menu XFCE.
- [ ] Executar a aplicação pelo terminal.
- [ ] Testar o emparelhamento Bluetooth.
- [ ] Testar a reconexão automática.
- [ ] Confirmar a retenção das chaves de emparelhamento.
- [ ] Testar a utilização de dois dispositivos.
- [ ] Testar a integração com a gestão de áudio.
- [ ] Confirmar que a aplicação funciona após reiniciar a sessão.
- [ ] Testar a desinstalação e verificar que não ficam ficheiros desnecessários.

### 6. Documentação
- [ ] Criar README.md.
- [ ] Descrever a finalidade e as funcionalidades.
- [ ] Documentar os requisitos e dependências.
- [ ] Documentar a compilação.
- [ ] Documentar a instalação e desinstalação.
- [ ] Explicar a utilização básica da aplicação.

### 7. Verificação final
- [ ] Compilar em modo release.
- [ ] Rever e corrigir avisos de compilação.
- [ ] Confirmar que não existem erros.
- [ ] Verificar a estrutura final dos ficheiros.
- [ ] Confirmar que a instalação e desinstalação são reversíveis.

Regras de preservação do projecto
- [ ] Não alterar a lógica Bluetooth, emparelhamento, chaves ou reconexão sem necessidade justificada.
- [ ] Não introduzir alterações funcionais durante a fase de internacionalização.
- [ ] Manter a instalação destinada exclusivamente ao computador mybsd.
- [ ] Validar cada etapa antes de avançar para a seguinte.
Ordem de execução: i18n → revisão da interface → ícone e XFCE → instalação → testes → documentação.

Esta checklist pode servir como documento de acompanhamento do projecto, assinalando cada tarefa apenas depois de efectivamente verificada
---
version: alpha
name: "Limi"
description: >-
  Aplicativo desktop de código aberto que conecta dois computadores para
  compartilhar mouse, teclado, áudio, arquivos e área de transferência.
colors:
  canvas: "#FFFCFA"
  surface: "#FFFFFF"
  surface-muted: "#F5F8F4"
  ink: "#203B36"
  ink-muted: "#526963"
  accent: "#176758"
  accent-hover: "#105345"
  accent-soft: "#E5F0EB"
  selection: "#DCEDE5"
  border: "#D3E2DB"
  focus: "#176758"
  mascot-light: "#E2EF97"
  peach: "#F0BFB1"
  peach-light: "#FBE9E2"
  success: "#176758"
  warning: "#865700"
  error: "#A83136"
  disabled: "#6D7974"
typography:
  display-xl:
    fontFamily: "Literata, Georgia, serif"
    fontSize: "48px"
    fontWeight: 400
    lineHeight: 1.12
  display-lg:
    fontFamily: "Literata, Georgia, serif"
    fontSize: "38px"
    fontWeight: 400
    lineHeight: 1.18
  panel-title:
    fontFamily: "Source Sans 3, system-ui, sans-serif"
    fontSize: "24px"
    fontWeight: 600
    lineHeight: 1.25
  heading:
    fontFamily: "Source Sans 3, system-ui, sans-serif"
    fontSize: "18px"
    fontWeight: 600
    lineHeight: 1.35
  body:
    fontFamily: "Source Sans 3, system-ui, sans-serif"
    fontSize: "16px"
    fontWeight: 400
    lineHeight: 1.6
  ui:
    fontFamily: "Source Sans 3, system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.4
  label:
    fontFamily: "Source Sans 3, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 600
    lineHeight: 1.4
spacing:
  xs: "4px"
  sm: "8px"
  md: "16px"
  lg: "24px"
  xl: "32px"
  section: "80px"
rounded:
  control: "8px"
  card: "16px"
  window: "24px"
  showcase: "30px"
---

# Limi

**Dois computadores. Um só mouse e teclado.**

Limi é uma proposta de nome inspirada em “limiar”, o ponto de passagem entre dois espaços. A ideia corresponde ao gesto principal do produto, mover o cursor de um computador para o outro. É um nome curto que pode conviver com Ethos como marca independente. A disponibilidade do nome para marca, domínio e repositório ainda precisa ser verificada.

O app permite usar o mesmo mouse e teclado em dois desktops e compartilhar áudio, arquivos e área de transferência. Cada computador continua identificado pela posição na mesa e pelo estado de conexão.

## Personalidade

A identidade deve transmitir tranquilidade, proximidade e clareza. A interface deve acolher quem conecta os computadores pela primeira vez e continuar rápida para quem usa o app todos os dias. O tom de voz é simples, direto e gentil.

## Mascote e marca

A marca usa a lagartixa C1, escolhida como referência visual. Sua cabeça arredondada, corpo verde-petróleo, área clara em amarelo-esverdeado e fundo pêssego formam uma figura simples e amigável. A lagartixa sugere movimento entre superfícies, assim como o cursor passa de uma tela para outra.

A arte usada no aplicativo está em [limi.svg](assets/limi.svg).

- **Imagem principal.** Use a arte C1 como referência em apresentações e em espaços amplos do site e do README.
- **Ícone do aplicativo.** Prepare uma versão própria a partir da personagem escolhida, com silhueta clara em tamanhos pequenos. Verifique o resultado em 16, 24, 32 e 64 px.
- **Bandeja do sistema.** Prepare uma versão simplificada de uma cor, legível em fundos claros e escuros.
- **Assinatura.** Combine a marca Limi com a personagem em proporções equilibradas. Use uma margem livre em volta da assinatura.
- **Arquivos.** A referência C1 é uma imagem raster. Versões vetoriais, ícone de aplicativo e ícone de bandeja precisam ser desenvolvidos a partir dela antes de serem usados no produto.

## Direção visual

A base usa branco quente, superfícies claras, texto verde-escuro e contornos suaves. O verde-petróleo do mascote identifica seleção, foco e ações importantes. O pêssego e o amarelo-esverdeado aparecem em ilustrações e detalhes de marca. Mantenha a área de trabalho calma para que o usuário encontre rapidamente os computadores e o estado de compartilhamento.

A inspiração do Bear aparece no espaço generoso, na tipografia acolhedora, nos cantos arredondados e nas ilustrações orgânicas. Para o desktop, priorize uma interface compacta o suficiente para configurar dispositivos com conforto.

## Cores

| Token | Valor | Uso |
|---|---|---|
| canvas | #FFFCFA | Fundo geral do site e superfícies amplas |
| surface | #FFFFFF | Janela, cartões e campos |
| surface-muted | #F5F8F4 | Área do mapa e agrupamentos |
| ink | #203B36 | Títulos e texto principal |
| ink-muted | #526963 | Descrições e informações secundárias |
| accent | #176758 | Ações, seleção, foco e silhueta da lagartixa |
| accent-hover | #105345 | Estado de interação de botões e links |
| selection | #DCEDE5 | Fundo do computador selecionado |
| border | #D3E2DB | Divisórias e contornos |
| mascot-light | #E2EF97 | Região clara da personagem |
| peach | #F0BFB1 | Fundo da arte C1 e detalhes decorativos |
| peach-light | #FBE9E2 | Fundo suave de ilustrações |

Use texto escuro sobre pêssego ou amarelo-claro. Verifique contraste de texto e controles em cada estado, incluindo foco e desativado. Para textos normais, adote pelo menos 4,5:1. Para elementos necessários à operação, adote pelo menos 3:1 contra as cores adjacentes.

## Tipografia

Use **Literata** em títulos de apresentação no site e em materiais editoriais. Use **Source Sans 3** no aplicativo, em textos, controles e navegação. As fontes devem ter fallback de sistema, conforme os tokens acima.

Na interface desktop, use título de painel de 24 px, títulos secundários de 18 px, texto de 16 px e rótulos de 13 a 14 px. Em áreas com informações densas, preserve espaçamento e legibilidade.

## Espaçamento e formas

A escala de espaçamento usa 4, 8, 16, 24 e 32 px. Use 80 px entre seções do site. Controles usam raio de 8 px, cartões de 16 px e janelas de apresentação de 24 a 30 px. Botões e campos devem ter área de interação confortável e foco visível.

Formas orgânicas em pêssego-claro e verde suave podem aparecer atrás de capturas do produto. Dentro do app, prefira fundos limpos e separação por cor suave ou linha fina.

## Componentes

| Componente | Tratamento |
|---|---|
| Janela | Fundo branco, barra superior curta com nome e acesso às configurações. |
| Botão principal | Fundo verde-petróleo, texto branco, raio de 8 px e rótulo que descreve a ação. Escureça no hover e mostre foco. |
| Botão secundário | Fundo branco, texto escuro e contorno discreto. |
| Campo | Fundo branco, rótulo visível, contorno neutro e indicação clara de erro ou foco. |
| Mapa de computadores | Região de fundo suave com cartões que representam as posições relativas dos dispositivos. |
| Cartão de computador | Nome, estado por extenso e identificação do computador local. A seleção usa contorno verde e fundo verde-claro. |
| Alternância | Controle com rótulo, estado textual e indicação de foco. A cor acompanha o texto. |
| Progresso | Nome do arquivo, progresso e resultado de transferência. |
| Mensagem de estado | Texto curto que explica o que aconteceu e apresenta uma ação quando necessária. |

## Tela principal

1. **Organizar computadores.** Mostre o computador local e o outro computador. Arrastar um cartão ajusta a posição relativa. Ofereça opções acessíveis pelo teclado para mover o cartão à esquerda, à direita, acima ou abaixo.
2. **Conexão.** Mostre o nome e o estado de cada computador. Quando não houver um segundo computador, apresente “Nenhum computador conectado” e a ação “Adicionar computador”.
3. **Compartilhamento.** Ao selecionar o outro computador, mostre controles individuais para áudio e área de transferência, além da ação “Enviar arquivo”. Informe o progresso, a conclusão e qualquer falha.
4. **Interrupção.** Mostre “Desconectado” no cartão e preserve a posição configurada para quando a conexão for restabelecida.
5. **Navegação.** Todos os controles devem ser alcançáveis pelo teclado. Use foco com contorno de 2 px e afastamento de 2 px. Identifique estados com texto e ícones, além de cor.

## Tom de voz

Use frases curtas e verbos de ação. Diga “Adicionar computador”, “Enviar arquivo”, “Conectado” e “Conexão interrompida”. Em erros, explique o ocorrido e apresente uma ação concreta quando houver uma disponível.

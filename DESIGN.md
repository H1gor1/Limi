---
version: alpha
name: "Limi"
description: >-
  Desktop application that connects computers to share a mouse, keyboard,
  audio, files, and clipboard content.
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

**Two computers. One mouse and keyboard.**

The name Limi comes from *limiar*, Portuguese for “threshold”. It refers to moving the pointer across the edge of a screen into another computer. Each computer remains identifiable by its position on the desk and its connection status.

## Personality

Use a calm, approachable, and clear tone. Guide people through their first connection while keeping everyday actions quick to reach. Use direct language and familiar terms.

## Mascot and identity

The gecko's rounded head, dark teal body, yellow-green markings, and peach background form a friendly silhouette. Its movement across surfaces reflects the pointer crossing between screens.

- **Primary artwork.** Use the gecko illustration in the [README](README.md) and other spacious placements. The source artwork is in [limi.svg](assets/limi.svg) and the app embeds [limi-brand.png](assets/limi-brand.png).
- **Application icon.** Keep the silhouette recognizable at 16, 24, 32, and 64 px.
- **System tray.** Use a simplified icon that reads on light and dark backgrounds. macOS uses a template image so the system can adapt it to the menu bar.
- **Wordmark.** Balance the Limi name with the gecko and leave clear space around the combination.

## Visual direction

Use warm white backgrounds, light surfaces, dark green text, and soft borders. The gecko's teal marks selection, focus, and primary actions. Peach and yellow-green accent illustrations and brand details. Keep the desktop interface compact enough to work comfortably while making connection and sharing status easy to find.

## Colors

| Token | Value | Use |
| --- | --- | --- |
| canvas | #FFFCFA | Overall background and large surfaces |
| surface | #FFFFFF | Window, cards, and fields |
| surface-muted | #F5F8F4 | Screen map and grouped sections |
| ink | #203B36 | Headings and primary text |
| ink-muted | #526963 | Descriptions and secondary information |
| accent | #176758 | Actions, selection, focus, and gecko silhouette |
| accent-hover | #105345 | Hover state for links and buttons |
| selection | #DCEDE5 | Selected computer background |
| border | #D3E2DB | Dividers and outlines |
| mascot-light | #E2EF97 | Light markings on the gecko |
| peach | #F0BFB1 | Main illustration background and decorative details |
| peach-light | #FBE9E2 | Soft illustration background |

Use dark text on peach or pale yellow. Check text and controls in each state, including focus and disabled states. Aim for at least 4.5:1 contrast for regular text and 3:1 against adjacent colors for controls needed to operate the app.

## Typography

Use **Literata** for display headings in web and editorial material. Use **Source Sans 3** for app text, controls, and navigation. Use the system fallbacks listed in the typography tokens.

On desktop, use 24 px panel titles, 18 px secondary headings, 16 px body text, and 13–14 px labels. Preserve spacing and legibility in dense sections.

## Spacing and shape

Use the 4, 8, 16, 24, and 32 px spacing scale. Use 80 px between web sections. Use an 8 px radius for controls, 16 px for cards, and 24–30 px for showcase frames. Give buttons and fields comfortable hit areas and visible focus.

Pale peach and green shapes can sit behind product screenshots. In the app, use clean backgrounds and separate areas with muted fills or fine borders.

## Components

| Component | Treatment |
| --- | --- |
| Window | White surface and compact top bar with the app name and navigation. |
| Primary button | Teal surface, white text, 8 px radius, and an action label. Darken on hover and show focus. |
| Secondary button | White surface, dark text, and a subtle border. |
| Field | White surface, visible label, neutral border, and a clear error or focus state. |
| Screen map | Muted surface with cards showing the relative positions of the computers. |
| Computer card | Show the name, written connection status, and whether the computer is local. Use a green outline and pale green surface for selection. |
| Toggle | Label the feature and show its state in text alongside color. |
| Progress | Show the filename, progress, and transfer result. |
| Status message | Briefly describe what happened and name the available next action. |

## Desktop flows

1. **Arrange computers.** Show both computers in **My desk**. Dragging the remote card changes its position. Provide keyboard-accessible controls for moving it left, right, above, or below.
2. **Check connection.** Show the name and connection status of each computer. When the list is empty, show **No computer connected** and **Add computer**.
3. **Share content.** Offer individual audio and clipboard controls for the selected computer, plus **Send file** with progress and a result.
4. **Handle disconnection.** Show **Disconnected** and preserve the saved position for reconnection.
5. **Support keyboard navigation.** Make controls reachable by keyboard and provide a clearly visible focus outline. Communicate status with text or icons alongside color.

## Voice and tone

Use short sentences and action verbs. Prefer direct labels such as **Add computer**, **Send file**, **Connected**, and **Connection lost**. Explain errors in plain language and name a concrete next action when one is available.

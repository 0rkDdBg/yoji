<script lang="ts">
  // Small line icons on a 24-unit grid, drawn in the current text color.
  // `fill` draws the icon solid (for example a star that is on).
  let { name, size = 16, fill = false }: { name: string; size?: number; fill?: boolean } = $props()

  const PATHS: Record<string, string> = {
    inbox: 'M3 13h5l1.5 2.5h5L16 13h5M5.5 5h13L21 13v6H3v-6z',
    unified: 'M3 14h5l1.5 2.5h5L16 14h5M5.5 7h13L21 14v6H3v-6zM7 3.5h10',
    unread: 'M14 6H3v13h18v-8M3 6l9 7 3.6-2.8M16 6a3 3 0 1 0 6 0 3 3 0 1 0-6 0',
    account: 'M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM4 21a8 8 0 0 1 16 0',
    drafts: 'M4 20h4L19 9l-4-4L4 16zM13 7l4 4',
    sent: 'M3 11 21 3l-8 18-2-8z',
    all_sent: 'M3 11 21 3l-8 18-2-8z',
    archive: 'M3 4h18v5H3zM5 9v11h14V9M10 13h4',
    trash: 'M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13',
    junk: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM5.6 5.6l12.8 12.8',
    flagged: 'm12 3 2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1L3.2 9.5l6.1-.9z',
    all: 'M3 7h18M3 12h18M3 17h18',
    threads: 'M4 10h16v10H4zM6 6.5h12M8 3h8',
    sort: 'M7 4v16M3.5 16.5 7 20l3.5-3.5M13 6h8M13 11h6M13 16h4',
    folder: 'M3 6h6l2 2h10v11H3z',
    clip: 'M8.5 12.5 15 6a3 3 0 0 1 4.2 4.2l-8.4 8.4a5 5 0 0 1-7.1-7.1L11 4.2',
    sync: 'M4 12a8 8 0 0 1 14-5.3L20 9M20 4v5h-5M20 12a8 8 0 0 1-14 5.3L4 15M4 20v-5h5',
    outbox: 'M3 13h5l1.5 2.5h5L16 13h5v6H3zM12 3v8M8.5 6.5 12 3l3.5 3.5',
    download: 'M12 4v11M7.5 10.5 12 15l4.5-4.5M4 19h16',
    x: 'M6 6l12 12M18 6 6 18',
    bullets: 'M9.5 6H20M9.5 12H20M9.5 18H20M4.5 6h.01M4.5 12h.01M4.5 18h.01',
    numbers: 'M10 6h10M10 12h10M10 18h10M4 4.5h1.5V9M3.5 14H6l-2.5 4H6',
    quote: 'M5 11h4v6H5zM5 11c0-3 1-5 4-6M14 11h4v6h-4zM14 11c0-3 1-5 4-6',
    code: 'M8 7l-5 5 5 5M16 7l5 5-5 5',
    link: 'M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1',
    image: 'M3 5h18v14H3zM3 16l5-5 4 4 3-3 6 6M15.5 9.5h.01',
    table: 'M3 5h18v14H3zM3 10h18M3 15h18M9 10v9M15 10v9',
    clear: 'M5 5h10M10 5 7.5 17M14 13l6 6M20 13l-6 6',
    clock: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3 2',
    warn: 'M12 3.5 2.5 20h19zM12 10v4.5M12 17.2v.3',
    lock: 'M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3',
    seal: 'M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6zM9 12l2 2 4-4.5',
    calendar: 'M4 6h16v14H4zM4 10h16M8 3v5M16 3v5',
    template: 'M5 3h9l5 5v13H5zM14 3v5h5M8 13h8M8 17h5',
    compose: 'M12 5H5v14h14v-7M17.5 3.5l3 3L12 15l-3.5.5.5-3.5z',
    reply: 'M9 7l-5 5 5 5M4 12h9a7 7 0 0 1 7 7',
    reply_all: 'M7 8l-4 4 4 4M12 8l-4 4 4 4M8 12h6a6 6 0 0 1 6 6',
    forward: 'M15 7l5 5-5 5M20 12h-9a7 7 0 0 0-7 7',
    move: 'M3 6h6l2 2h10v11H3zM9 13.5h6M12.5 11l2.5 2.5-2.5 2.5',
    read: 'M3 10l9-6 9 6v10H3zM3 10l9 6 9-6',
    mail: 'M3 6h18v13H3zM3 7l9 7 9-7',
    star: 'm12 3 2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1L3.2 9.5l6.1-.9z',
    back: 'M19 12H5M11 6l-6 6 6 6',
    up: 'M6 15l6-6 6 6',
    down: 'M6 9l6 6 6-6',
    expand: 'M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7',
    more: 'M5 11a1 1 0 1 0 0 2 1 1 0 0 0 0-2zM12 11a1 1 0 1 0 0 2 1 1 0 0 0 0-2zM19 11a1 1 0 1 0 0 2 1 1 0 0 0 0-2z',
    search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM16 16l4.5 4.5',
    settings: 'M4 7h10M18 7h2M4 17h2M10 17h10M14 5v4M6 15v4',
    check: 'M5 12.5l4.5 4.5L19 7.5',
    command: 'M5 8l4 4-4 4M12 16h7',
    keys: 'M3 6h18v12H3zM7 10h.01M11 10h.01M15 10h.01M7 14h10',
    tick: 'M4 4h16v16H4zM8 12.5l3 3 5-6.5',
  }
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill={fill ? 'currentColor' : 'none'} stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  <path d={PATHS[name] ?? PATHS.folder} />
</svg>

<style>
  svg {
    flex: none;
    vertical-align: -3px;
  }
</style>

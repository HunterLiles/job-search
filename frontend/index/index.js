function show(id) {
  for (const card of document.querySelectorAll("#postings > .terminal-card"))
    card.hidden = card.id !== id;
}

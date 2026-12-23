const pageLang = document.documentElement.lang;
const pageLinks = document.querySelectorAll('.language a');
for (const link of pageLinks) {
  link.addEventListener('click', () => {
    link.hash = location.hash;
    try { localStorage.setItem('versehud-language', link.lang); } catch {}
  });
}
try {
  if (pageLang === 'en' && localStorage.getItem('versehud-language') === 'pl') {
    location.replace(pageLinks[1].href + location.hash);
  }
} catch {}

const canvas = document.querySelector('.canvas');
if (canvas) setupEditor();

function setupEditor() {
  const blocks = [...canvas.querySelectorAll('.block')];
  const readings = [...document.querySelectorAll('.readings button')];
  const modes = [...document.querySelectorAll('.modes button')];
  const layout = document.querySelector('#layout');
  const output = document.querySelector('output');
  const layouts = [
    [['graph', .05, .08], ['bar', .05, .31], ['gauge', .95, .08]],
    [['number', .05, .08], ['number', .05, .27], ['number', .05, .46]],
    [['gauge', .05, .94], ['gauge', .31, .94], ['gauge', .57, .94]]
  ];
  let selected, drag;
  const positions = new Map();

  function press(button, active) {
    button.setAttribute('aria-pressed', String(active));
  }

  function select(block) {
    selected = block;
    blocks.forEach((item, index) => {
      press(item, item === selected);
      press(readings[index], item === selected);
    });
    modes.forEach(button => press(button, button.dataset.mode === block.dataset.style));
  }

  // Store fractions of the available travel so edge positions survive resizes.
  function place(block, x, y) {
    const limit = value => Math.max(0, Math.min(1, value));
    const pos = [limit(x), limit(y)];
    positions.set(block, pos);
    block.style.left = pos[0] * (canvas.clientWidth - block.offsetWidth - 12) + 6 + 'px';
    block.style.top = pos[1] * (canvas.clientHeight - block.offsetHeight - 12) + 6 + 'px';
  }

  function move(block, dx, dy) {
    const [x,y] = positions.get(block);
    place(block, x + dx / (canvas.clientWidth - block.offsetWidth - 12),
      y + dy / (canvas.clientHeight - block.offsetHeight - 12));
  }

  function describe() {
    output.textContent = selected.dataset.name + ' ' +
      positions.get(selected).map(value => Math.round(value * 100) + '%').join(', ');
  }

  function display(block, mode, x, y) {
    block.dataset.style = mode;
    block.querySelector('img').src = 'assets/' + block.dataset.name + '-' + mode + '.webp';
    place(block, x, y);
  }

  function arrange() {
    layouts[layout.selectedIndex].forEach((spec, i) => display(blocks[i], ...spec));
    select(blocks[0]);
    output.textContent = layout.selectedOptions[0].textContent;
  }

  blocks.forEach((block, i) => {
    block.disabled = false;
    block.ondragstart = event => event.preventDefault();
    readings[i].onclick = () => select(block);
    block.onfocus = block.onclick = () => select(block);
    block.onpointerdown = event => {
      if (drag || event.button !== 0) return;
      event.preventDefault();
      select(block);
      block.focus({preventScroll:true});
      block.setPointerCapture(event.pointerId);
      block.classList.add('dragging');
      drag = {id:event.pointerId, x:event.clientX, y:event.clientY};
    };
    block.onpointermove = event => {
      if (event.pointerId !== drag?.id) return;
      move(block, event.clientX - drag.x, event.clientY - drag.y);
      drag.x = event.clientX;
      drag.y = event.clientY;
    };
    block.onlostpointercapture = () => {
      block.classList.remove('dragging');
      drag = null;
      describe();
    };
    block.onkeydown = event => {
      const arrows = {ArrowLeft:[-1,0], ArrowRight:[1,0], ArrowUp:[0,-1], ArrowDown:[0,1]};
      if (!Object.hasOwn(arrows, event.key)) return;
      event.preventDefault();
      move(block, ...arrows[event.key].map(n => n * (event.shiftKey ? 10 : 1)));
      describe();
    };
  });

  canvas.onclick = event => {
    if (event.target.closest('.block')) return;
    const rect = selected.getBoundingClientRect();
    move(selected, event.clientX - rect.x - rect.width / 2, event.clientY - rect.y - rect.height / 2);
    describe();
  };
  modes.forEach(button => button.onclick = () => {
    display(selected, button.dataset.mode, ...positions.get(selected));
    select(selected);
    output.textContent = selected.dataset.name + ', ' + button.textContent;
  });
  layout.onchange = arrange;
  document.querySelector('#reset').onclick = () => {
    layout.selectedIndex = 0;
    arrange();
  };
  document.querySelector('.inspector').hidden = false;
  document.querySelector('#hint').hidden = false;
  arrange();
  const observer = new ResizeObserver(items => {
    for (const item of items) {
      const changed = item.target === canvas ? blocks : [item.target];
      for (const block of changed) place(block, ...positions.get(block));
    }
  });
  [canvas, ...blocks].forEach(item => observer.observe(item));
}

-- Embedded termmouse.nvim + nvssh bootstrap
-- Keyboard-driven mouse for Neovim :terminal buffers (Claude Code, Codex, htop, ...)
--
--   <M-m>            toggle mouse mode (terminal or normal mode, terminal buffers)
--   arrows           move the virtual mouse cursor (drag while the button is held)
--   <S-arrows>       move 5 cells at a time
--   <C-Up>/<C-Down>  wheel up / down      <C-Left>/<C-Right>  wheel left / right
--   <CR>             toggle the left button: press, then release (= click / end drag)
--   <Esc>            leave mouse mode (releases the button first if held)

if vim.g.nvssh_termmouse_loaded then
  return
end
vim.g.nvssh_termmouse_loaded = true

local M = {}

local ns = vim.api.nvim_create_namespace('termmouse')
local state = {} -- per buffer: { x, y, held, win }
local KEYS = {
  '<Up>', '<Down>', '<Left>', '<Right>',
  '<S-Up>', '<S-Down>', '<S-Left>', '<S-Right>',
  '<C-Up>', '<C-Down>', '<C-Left>', '<C-Right>',
  '<CR>', '<Esc>',
}

vim.api.nvim_set_hl(0, 'TermMouseCursor', { default = true, reverse = true, bold = true })
vim.api.nvim_set_hl(0, 'TermMouseHeld', { default = true, bg = '#d75f00', fg = '#000000', bold = true })

local function send(buf, seq)
  local job = vim.b[buf].terminal_job_id
  if job then
    vim.api.nvim_chan_send(job, seq)
  end
end

local function sgr(buf, button, s, final)
  send(buf, string.format('\27[<%d;%d;%d%s', button, s.x, s.y, final))
end

local function screen_size(s)
  local win = s.win
  local info = vim.fn.getwininfo(win)[1]
  return vim.api.nvim_win_get_width(win) - (info and info.textoff or 0), vim.api.nvim_win_get_height(win)
end

-- Buffer line (0-based) of screen row y: the screen is the last `height` lines.
local function screen_line(buf, s)
  local _, h = screen_size(s)
  return math.max(vim.api.nvim_buf_line_count(buf) - h, 0) + s.y - 1
end

local function draw(buf)
  local s = state[buf]
  vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
  if not s then
    return
  end
  local lnum = screen_line(buf, s)
  if lnum >= vim.api.nvim_buf_line_count(buf) then
    return
  end
  local ch = ' '
  local bytecol = vim.fn.virtcol2col(s.win, lnum + 1, s.x)
  if bytecol > 0 then
    local line = vim.api.nvim_buf_get_lines(buf, lnum, lnum + 1, false)[1] or ''
    local c = vim.fn.strpart(line, bytecol - 1, 1, true)
    if c ~= '' and vim.fn.strdisplaywidth(c) == 1 then
      ch = c
    end
  end
  vim.api.nvim_buf_set_extmark(buf, ns, lnum, 0, {
    virt_text = { { ch, s.held and 'TermMouseHeld' or 'TermMouseCursor' } },
    virt_text_win_col = s.x - 1,
    priority = 1000,
  })
end

local function status(s)
  vim.api.nvim_echo({ { s and (s.held and '-- MOUSE (held) --' or '-- MOUSE --') or '', 'ModeMsg' } }, false, {})
end

local function move(buf, dx, dy)
  local s = state[buf]
  local w, h = screen_size(s)
  s.x = math.min(math.max(s.x + dx, 1), w)
  s.y = math.min(math.max(s.y + dy, 1), h)
  if s.held then
    sgr(buf, 32, s, 'M') -- motion with the left button held
  end
  draw(buf)
end

local function wheel(buf, button)
  sgr(buf, button, state[buf], 'M')
end

local function toggle_button(buf)
  local s = state[buf]
  if s.held then
    sgr(buf, 0, s, 'm')
  else
    sgr(buf, 0, s, 'M')
  end
  s.held = not s.held
  draw(buf)
  status(s)
end

function M.disable(buf)
  buf = buf or vim.api.nvim_get_current_buf()
  local s = state[buf]
  if not s then
    return
  end
  if s.held then
    sgr(buf, 0, s, 'm')
  end
  state[buf] = nil
  for _, k in ipairs(KEYS) do
    pcall(vim.keymap.del, 't', k, { buffer = buf })
  end
  vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
  status(nil)
end

function M.enable(buf)
  buf = buf or vim.api.nvim_get_current_buf()
  if vim.bo[buf].buftype ~= 'terminal' or state[buf] then
    return
  end
  local win = vim.fn.bufwinid(buf)
  if win == -1 then
    return
  end
  -- Start at the terminal cursor.
  local cur = vim.api.nvim_win_get_cursor(win)
  local h = vim.api.nvim_win_get_height(win)
  local top = math.max(vim.api.nvim_buf_line_count(buf) - h, 0)
  local s = { win = win, held = false, x = 1, y = math.max(cur[1] - top, 1) }
  s.x = math.max(vim.fn.virtcol({ cur[1], cur[2] + 1 }, false, win), 1)
  state[buf] = s
  local w, hh = screen_size(s)
  s.x, s.y = math.min(s.x, w), math.min(s.y, hh)

  local function map(lhs, fn)
    vim.keymap.set('t', lhs, fn, { buffer = buf, nowait = true, desc = 'termmouse' })
  end
  map('<Up>', function() move(buf, 0, -1) end)
  map('<Down>', function() move(buf, 0, 1) end)
  map('<Left>', function() move(buf, -1, 0) end)
  map('<Right>', function() move(buf, 1, 0) end)
  map('<S-Up>', function() move(buf, 0, -5) end)
  map('<S-Down>', function() move(buf, 0, 5) end)
  map('<S-Left>', function() move(buf, -5, 0) end)
  map('<S-Right>', function() move(buf, 5, 0) end)
  map('<C-Up>', function() wheel(buf, 64) end)
  map('<C-Down>', function() wheel(buf, 65) end)
  map('<C-Left>', function() wheel(buf, 66) end)
  map('<C-Right>', function() wheel(buf, 67) end)
  map('<CR>', function() toggle_button(buf) end)
  map('<Esc>', function() M.disable(buf) end)

  draw(buf)
  status(s)
  if vim.api.nvim_get_mode().mode ~= 't' then
    vim.cmd.startinsert()
  end
end

function M.toggle(buf)
  buf = buf or vim.api.nvim_get_current_buf()
  if state[buf] then
    M.disable(buf)
  else
    M.enable(buf)
  end
end

-- Test hook.
M._state = state

function M.setup(opts)
  local key = (opts and opts.key) or '<M-m>'
  vim.keymap.set({ 't', 'n' }, key, function()
    if vim.bo.buftype == 'terminal' then
      M.toggle()
    end
  end, { desc = 'Toggle terminal mouse mode' })
  local group = vim.api.nvim_create_augroup('termmouse', { clear = true })
  -- Keep the virtual cursor on its screen row while the program redraws.
  vim.api.nvim_create_autocmd({ 'TextChangedT', 'WinResized' }, {
    group = group,
    callback = function(ev)
      local buf = ev.buf
      if state[buf] then
        vim.schedule(function()
          if state[buf] then
            draw(buf)
          end
        end)
      end
    end,
  })
  vim.api.nvim_create_autocmd({ 'TermClose', 'BufWipeout' }, {
    group = group,
    callback = function(ev)
      state[ev.buf] = nil
    end,
  })
end

if not package.loaded['termmouse'] then
  package.loaded['termmouse'] = M
end

M.setup()

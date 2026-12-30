# goatty's built-in fzf-tab plugin: completion styles and previews, read
# before fzf-tab itself is sourced. fzf reads goatty's options file (the
# fzf plugin's), so the menu has the theme's colors and the preview layout.
# zstyles you set yourself in ~/.config/goatty/zshrc come later and win.

# fzf-tab takes over the menu: no zsh menu, no group headers or colored
# group markers, / accepts a directory and completes inside it.
zstyle ':completion:*' menu no
zstyle ':completion:*:git-checkout:*' sort false
zstyle ':fzf-tab:*' prefix ''
zstyle ':fzf-tab:*' show-group none
zstyle ':fzf-tab:*' single-group ''
zstyle ':fzf-tab:*' group-colors ''
zstyle ':fzf-tab:*' default-color ''
zstyle ':fzf-tab:*' continuous-trigger '/'
# Your own FZF_DEFAULT_OPTS apply here too.
zstyle ':fzf-tab:*' use-fzf-default-opts yes

# Room for the matches next to a preview (#708). fzf-tab makes the menu as
# high as its matches plus 2 lines, but a preview below the list (narrow
# panes, Ctrl+/, kill) takes its lines from that, so with a few matches none
# of them showed. `-e` runs this when fzf-tab looks the style up, after it
# read fzf_preview and fzf_flags (its `-ftb-fzf`'s locals): a menu with a
# preview gets at least 12 lines, any other stays as small as its matches.
# fzf-tab caps the menu at two thirds of the terminal; in one with under 9
# lines that can't hold both, so a preview that would go below starts hidden
# instead (Ctrl+/ shows it).
zstyle -e ':fzf-tab:*' fzf-min-height '
  reply=(0)
  if [[ -n ${fzf_preview-} ]]; then
    reply=(12)
    (( LINES >= 9 )) || fzf_flags+=("--preview-window=right:60%,border-left,wrap,<80(hidden)")
  fi'

# Keys typed after Tab, read without blocking (#615). Before opening fzf,
# fzf-tab adds what's waiting on the terminal to the query with
# `dd iflag=nonblock < /dev/tty`, but not every dd honors nonblock: uutils
# coreutils' (CachyOS, Ubuntu 25.10) waits for the next key instead, so Tab
# hangs, and the key that wakes it (a second Tab, a focus report) becomes
# the query, which matches nothing: fzf opens with no matches. This wraps
# fzf-tab's `-ftb-fzf` (autoload skips a function that's already defined):
# it reads the waiting keys itself with zselect/sysread (no process) and
# points fzf-tab's dd at `true`. fzf-tab calls `-ftb-fzf` inside `$(…)`, so
# the swap below only lasts that subshell. Without zselect, or with a
# fzf-tab that no longer autoloads `-ftb-fzf`, it's fzf-tab as it ships.
if zmodload zsh/zselect zsh/system 2>/dev/null; then
  -ftb-fzf() {
    builtin unfunction -- -ftb-fzf
    builtin autoload -Uz +X -- -ftb-fzf 2>/dev/null || return 1
    local _goatty_chunk
    integer _goatty_fd
    if { exec {_goatty_fd}</dev/tty } 2>/dev/null; then
      while zselect -t 0 -r $_goatty_fd && sysread -i $_goatty_fd -s 4096 _goatty_chunk; do
        _ftb_query+=$_goatty_chunk
      done
      exec {_goatty_fd}<&-
      builtin hash gdd=${commands[true]:-/usr/bin/true}
    fi
    -ftb-fzf "$@"
  }
fi

if [[ $goatty_settings[previews] == true ]]; then
  () {
    # Directories with eza, files with bat (batcat on Debian and Ubuntu), in
    # the terminal's colors. Each needs its tool; without both, paths get
    # no preview.
    # Versions: eza 0.15 has --icons=always, bat 0.18 the ansi theme.
    local c dir file
    if (( $+commands[eza] )) && _goatty_version eza && [[ -n $REPLY ]] && _goatty_version_ge $REPLY 0.15.0; then
      dir='eza -1 --icons=always --color=always --group-directories-first -- $realpath'
      _goatty_state[helper:eza]="ok"$'\t'"$commands[eza]"
    else
      _goatty_state[helper:eza]=missing
    fi
    for c in bat batcat; do
      (( $+commands[$c] )) || continue
      _goatty_version $c
      [[ -n $REPLY ]] && _goatty_version_ge $REPLY 0.18.0 || continue
      file="$c --color=always --style=numbers --line-range=:200 --theme=\${BAT_THEME:-ansi} -- \$realpath 2>/dev/null"
      _goatty_state[helper:bat]="ok"$'\t'"$commands[$c]"
      break
    done
    [[ -n $file ]] || _goatty_state[helper:bat]=missing
    if [[ -n $dir$file ]]; then
      zstyle ':fzf-tab:complete:*:*' fzf-preview "
        if [[ -d \$realpath ]]; then ${dir:-:}
        elif [[ -f \$realpath ]]; then ${file:-:}
        fi"
    fi
    [[ -n $dir ]] && zstyle ':fzf-tab:complete:(cd|__zoxide_z):*' fzf-preview $dir
  }

  # Options and the first word of a command: nothing worth previewing.
  zstyle ':fzf-tab:complete:*:options' fzf-preview
  zstyle ':fzf-tab:complete:*:argument-1' fzf-preview

  # kill, ps: the process's whole command line.
  zstyle ':completion:*:*:*:*:processes' command "ps -u $USER -o pid,user,comm -w -w"
  zstyle ':fzf-tab:complete:(kill|ps):argument-rest' fzf-preview 'ps -p $word -o args= -ww 2>/dev/null'
  zstyle ':fzf-tab:complete:(kill|ps):argument-rest' fzf-flags --preview-window=down:3:wrap

  # The command itself: its man page; a directory (auto_cd): its contents.
  zstyle ':fzf-tab:complete:-command-:*' fzf-preview "
    if [[ -d \$realpath ]]; then ${dir:-:}
    else MANWIDTH=\$FZF_PREVIEW_COLUMNS man \$word 2>/dev/null
    fi"

  # Variables: their value.
  zstyle ':fzf-tab:complete:(-parameter-|-brace-parameter-|export|unset|expand):*' fzf-preview 'print -r -- ${(P)word}'

  # git: the diff of a changed file, the last commit of a branch or tag.
  zstyle ':fzf-tab:complete:git-(add|diff|restore):*' fzf-preview 'git diff --color=always -- $word 2>/dev/null'
  zstyle ':fzf-tab:complete:git-log:*' fzf-preview 'git log --color=always -1 $word 2>/dev/null'
  zstyle ':fzf-tab:complete:git-(checkout|switch):*' fzf-preview \
    'git log --color=always -1 $word 2>/dev/null || git show --color=always $word 2>/dev/null'
  zstyle ':fzf-tab:complete:git-show:*' fzf-preview 'git show --color=always $word 2>/dev/null'

  # Services, tldr pages, man pages.
  zstyle ':fzf-tab:complete:systemctl-*:*' fzf-preview 'SYSTEMD_COLORS=1 systemctl status -- $word 2>/dev/null'
  zstyle ':fzf-tab:complete:tldr:argument-1' fzf-preview 'tldr --color=always $word 2>/dev/null'
  zstyle ':fzf-tab:complete:(\\|*/|)man:*' fzf-preview 'MANWIDTH=$FZF_PREVIEW_COLUMNS man $word 2>/dev/null'
fi

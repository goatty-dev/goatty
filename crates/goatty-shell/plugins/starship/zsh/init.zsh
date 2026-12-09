# goatty's built-in Starship plugin. goatty generates starship.toml from the
# prompt settings (starship-plain.toml, without Nerd Font icons, for other
# terminals: the .zshrc picks); your own config wins when prefer_user_config is on.
typeset -gi _goatty_starship_managed=0
if [[ ${goatty_settings[prefer_user_config]:-} != true ]] || [[ -z ${STARSHIP_CONFIG:-} && ! -e $HOME/.config/starship.toml ]]; then
  builtin export STARSHIP_CONFIG=$_goatty_dir/${_goatty_starship_toml:-starship.toml}
  _goatty_starship_managed=1
fi
# Starship logs a warning into the terminal whenever a module's command
# outlives command_timeout (git or rustc right after login, under load).
# The prompt just leaves that module out; keep it quiet unless you ask.
builtin export STARSHIP_LOG=${STARSHIP_LOG:-error}
() {
  builtin emulate -L zsh
  local cfg=${STARSHIP_CONFIG:-$HOME/.config/starship.toml}
  local -A cfg_st
  typeset -g _goatty_starship_key=none
  typeset -g _goatty_starship_name=starship
  if [[ -e $cfg ]] && (( $+builtins[zstat] )) && builtin zstat -F '%s.%N' -H cfg_st -- "${cfg:A}" 2>/dev/null; then
    _goatty_starship_key="${cfg:A}:${cfg_st[device]}:${cfg_st[inode]}:${cfg_st[size]}:${cfg_st[mtime]}:${cfg_st[ctime]}"
  fi
  if (( _goatty_starship_managed )); then
    _goatty_starship_key+=":managed:v3"
  fi
  if [[ ${TERM:-} == dumb ]]; then
    _goatty_starship_key+=":dumb"
    _goatty_starship_name=starship-dumb
  fi
}
# Render goatty's managed Starship prompt with narrow-pane fallback and BCE
# cleanup: when the first line would overflow $COLUMNS, fall back to the
# `compact` profile (drops right-side / secondary modules) and then `minimal`
# (directory only), and clear to end-of-line with the default background before
# each line break so wrapped colored segments never bleed across a row.
_goatty_starship_prompt() {
  builtin emulate -L zsh
  local bin=$1; shift
  local out=$("$bin" prompt "$@" 2>/dev/null)
  local cols=${COLUMNS:-0}
  if (( cols > 0 )) && [[ -n $out ]]; then
    local lead='' body=$out
    while [[ $body == $'\n'* ]]; do
      lead+=$'\n'
      body=${body#$'\n'}
    done
    local multiline=0 line1=$body
    if [[ $body == *$'\n'* ]]; then
      multiline=1
      line1=${body%%$'\n'*}
    fi
    local vis=${(S)line1//\%\{*\%\}/}
    vis=${vis//\%\%/%}
    local limit=$cols
    (( ! multiline && cols > 24 )) && (( limit = cols - 12 ))
    if (( ${(m)#vis} > limit )); then
      local alt=$("$bin" prompt --profile=compact "$@" 2>/dev/null)
      if [[ -n $alt ]]; then
        out=$alt
        lead='' body=$out
        while [[ $body == $'\n'* ]]; do
          lead+=$'\n'
          body=${body#$'\n'}
        done
        line1=${body%%$'\n'*}
        vis=${(S)line1//\%\{*\%\}/}
        vis=${vis//\%\%/%}
        if (( ${(m)#vis} > limit )); then
          alt=$("$bin" prompt --profile=minimal "$@" 2>/dev/null)
          if [[ -n $alt ]]; then
            out=$alt
            lead='' body=$out
            while [[ $body == $'\n'* ]]; do
              lead+=$'\n'
              body=${body#$'\n'}
            done
          fi
        fi
      fi
    fi
    if [[ $body == *$'\n'* ]]; then
      local nl=$'\n'
      local bce=$'%{\e[0m\e[K%}\n'
      out="${lead}${body//$nl/$bce}"
    fi
  fi
  builtin print -rn -- "$out"
}
_goatty_starship_post() {
  builtin emulate -L zsh
  local bin=$1 out=$2
  if [[ ${TERM:-} != dumb ]]; then
    local p2='' have_p2=0
    if [[ $out == *'PROMPT2="$('* ]]; then
      if p2=$(ARGV0=${3:-$bin} STARSHIP_SHELL=zsh "$bin" prompt --continuation 2>/dev/null); then
        have_p2=1
      fi
    fi
    if (( have_p2 || _goatty_starship_managed )); then
      local -a lines=("${(@f)out}")
      local i prefix suffix
      for i in {1..${#lines}}; do
        if (( have_p2 )) && [[ ${lines[$i]} == PROMPT2=\"\$\(*\)\" ]]; then
          lines[$i]="PROMPT2=${(qq)p2}"
        elif (( _goatty_starship_managed )) && [[ ${lines[$i]} == "PROMPT='\$("*' prompt '*")'" ]]; then
          prefix=${lines[$i]%%' prompt '*}
          suffix=${lines[$i]#*' prompt '}
          lines[$i]="PROMPT='\$(_goatty_starship_prompt ${prefix#"PROMPT='\$("} ${suffix}"
        fi
      done
      out=${(F)lines}
    fi
  fi
  REPLY=$out
}
_goatty_rc=0
_goatty_cached_init -p _goatty_starship_post "$_goatty_starship_name" "$_goatty_starship_key" starship init zsh --print-full-init || _goatty_rc=$?
if (( _goatty_rc == 0 )) && { [[ ! -r $REPLY ]] || { ! builtin source -- "$REPLY" && [[ ! -r $REPLY ]]; }; }; then
  _goatty_rc=0
  _goatty_cached_init -n -p _goatty_starship_post "$_goatty_starship_name" "$_goatty_starship_key" starship init zsh --print-full-init || _goatty_rc=$?
fi
if (( _goatty_rc == 2 )); then
  builtin eval "$_goatty_init_code"
fi
builtin unset _goatty_starship_name _goatty_starship_key _goatty_starship_managed _goatty_init_code _goatty_rc
builtin unfunction _goatty_starship_post 2>/dev/null

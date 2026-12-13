# goatty expansions (#89, #380, shell.expansions): words that turn into a
# command while you type. `| top 20` + Space becomes `| head -n 20`; `gc`
# at the start of a command can become `git commit -m "▏"` with the cursor
# between the quotes.
#
# The rules are data (expansions.zsh, generated from the plugins'
# [[expansion]] tables and host.json's expansions): for each, a regular
# expression for the end of the text left of the cursor, and what to put
# there instead. This file is the same for everyone; no plugin code runs.
#
# * Space expands the rule that matches what's left of the cursor. Only
#   rules whose last word was just typed are tried (a hash lookup), so a
#   Space costs next to nothing. A rule whose text has a cursor mark (\x02)
#   puts the rest right of the cursor; it and a rule ending where you go on
#   typing (an open quote, `=`, `/`) add no space (_goatty_exp_nospace).
# * Enter on a line that ends in a rule expands it and stops, so you see
#   the command before it runs. Enter again runs it.
# * Backspace right after an expansion brings back what you typed (both
#   sides of the cursor). "Right after" is zsh's undo change number, not
#   $LASTWIDGET: zsh-autosuggestions runs its own widget when a suggestion
#   arrives (async), which would make every expansion look like an old one.
# * A dim line below the prompt says what was expanded (shell.expansion_hint,
#   the expansion-hint feature). It's a completion listing with no matches,
#   because `zle -M` can't have colors.
# * Never inside quotes, and never in pasted text (a paste doesn't go
#   through these widgets).

typeset -ga _goatty_exp_re _goatty_exp_to _goatty_exp_say _goatty_exp_nospace
typeset -gA _goatty_exp_last _goatty_exp_last2
builtin source -- "$_goatty_dir/expansions.zsh" || return 1
typeset -g _goatty_exp_undo='' _goatty_exp_after='' _goatty_exp_after_r='' _goatty_exp_done='' _goatty_exp_msg=''
integer -g _goatty_exp_nosp=0 _goatty_exp_hint=1
(( ${+functions[_goatty_on]} )) && ! _goatty_on expansion-hint && _goatty_exp_hint=0

# Whether the end of $1 is inside quotes.
_goatty_exp_quoted() {
  local s=$1 q='' c
  integer i
  for (( i = 1; i <= $#s; i++ )); do
    c=$s[i]
    if [[ -z $q ]]; then
      case $c in
        \\) (( i++ )) ;;
        [\'\"]) q=$c ;;
      esac
    elif [[ $q == '"' && $c == \\ ]]; then
      (( i++ ))
    elif [[ $c == $q ]]; then
      q=''
    fi
  done
  [[ -n $q ]]
}

# Replace the end of LBUFFER by the first rule that matches it. Status 1
# when none does.
_goatty_exp_apply() {
  emulate -L zsh -o extended_glob
  local left=$LBUFFER
  local w1=${left##*[[:space:]]}
  [[ -n $w1 ]] || return 1
  local before=${left[1,-$#w1-1]}
  before=${before%%[[:space:]]##}
  local w2=${before##*[[:space:]]}
  local ids=${_goatty_exp_last[$w1]-}
  [[ -n $w2 ]] && ids+=" ${_goatty_exp_last2[$w2]-}"
  [[ -n ${ids// /} ]] || return 1
  local sep=$'\x01' cur=$'\x02' out lout rout i
  integer k
  local -a parts match mbegin mend
  local MATCH MBEGIN MEND
  for i in ${=ids}; do
    [[ $left =~ ${_goatty_exp_re[i]} ]] || continue
    _goatty_exp_quoted "$left" && return 1
    parts=("${(@ps:$sep:)_goatty_exp_to[i]}")
    out=''
    for (( k = 1; k <= $#parts; k++ )); do
      if (( k % 2 )); then
        out+=$parts[k]
      else
        out+=$match[$parts[k]]
      fi
    done
    lout=$out rout=''
    if [[ $out == *$cur* ]]; then
      lout=${out%%$cur*} rout=${out#*$cur}
    fi
    _goatty_exp_undo=$UNDO_CHANGE_NO
    LBUFFER=${left[1,MBEGIN-1]}$match[1]$lout
    RBUFFER=$rout$RBUFFER
    _goatty_exp_after=$LBUFFER _goatty_exp_after_r=$RBUFFER
    _goatty_exp_nosp=${_goatty_exp_nospace[i]:-0}
    _goatty_exp_msg="${MATCH[$#match[1]+1,-1]}  →  $lout$rout    (Backspace: undo)"
    return 0
  done
  return 1
}

# After an expansion: remember where the undo history is (Backspace undoes
# it only from there) and show the hint.
_goatty_exp_expanded() {
  _goatty_exp_done=$UNDO_CHANGE_NO
  (( _goatty_exp_hint )) || return 0
  # Its status is "no matches"; that's not an error (and must not beep).
  zle goatty-expand-hint
  return 0
}

# The hint's "completion": nothing to insert, only the dim message.
# `builtin`: fzf-tab replaces compadd.
_goatty_exp_hint_list() {
  builtin compadd -x "%F{8}${_goatty_exp_msg//\%/%%}%f"
}

# Right after a paste: what was pasted stays as it is.
_goatty_exp_pasted() { [[ $LASTWIDGET == *bracketed-paste* ]] }

goatty-expand-space() {
  # Not after a paste, and not in the middle of a word.
  if ! _goatty_exp_pasted && [[ -z $RBUFFER || $RBUFFER == [[:space:]]* ]] && _goatty_exp_apply; then
    (( _goatty_exp_nosp )) || zle self-insert
    _goatty_exp_expanded
    return 0
  fi
  zle self-insert
}

goatty-expand-accept() {
  # Shown, not run: Enter again runs it.
  if [[ -z $RBUFFER ]] && ! _goatty_exp_pasted && _goatty_exp_apply; then
    _goatty_exp_expanded
    return 0
  fi
  zle accept-line
}

goatty-expand-backspace() {
  if [[ -n $_goatty_exp_undo && $UNDO_CHANGE_NO == "$_goatty_exp_done" && $RBUFFER == "$_goatty_exp_after_r" \
     && ( $LBUFFER == "$_goatty_exp_after" || $LBUFFER == "$_goatty_exp_after " ) ]]; then
    zle undo $_goatty_exp_undo
    _goatty_exp_undo=''
    zle -M ''
    return 0
  fi
  _goatty_exp_undo=''
  zle backward-delete-char
}

# Nothing to expand: leave the keys alone.
(( $#_goatty_exp_re )) || return 0
zle -N goatty-expand-space
zle -N goatty-expand-accept
zle -N goatty-expand-backspace
zle -C goatty-expand-hint list-choices _goatty_exp_hint_list

# Enter is goatty-expand-accept, not accept-line, so zsh-autosuggestions
# would treat it as a widget that edits the line and put the grey
# suggestion back after the line was accepted, leaving it in the scrollback
# above the output (#341). Have it clear the suggestion like accept-line.
# The array exists only once the plugin is sourced (after this file); it
# binds its widgets in its own precmd hook, which runs after this one.
_goatty_exp_autosuggest() {
  precmd_functions=(${precmd_functions:#_goatty_exp_autosuggest})
  (( ${+ZSH_AUTOSUGGEST_CLEAR_WIDGETS} )) || return 0
  (( ${ZSH_AUTOSUGGEST_CLEAR_WIDGETS[(Ie)goatty-expand-accept]} )) || ZSH_AUTOSUGGEST_CLEAR_WIDGETS+=(goatty-expand-accept)
  # The hint only draws below the line: nothing to suggest for.
  (( ${ZSH_AUTOSUGGEST_IGNORE_WIDGETS[(Ie)goatty-expand-hint]} )) || ZSH_AUTOSUGGEST_IGNORE_WIDGETS+=(goatty-expand-hint)
}
precmd_functions+=(_goatty_exp_autosuggest)

() {
  local km
  for km in emacs viins; do
    bindkey -M $km ' ' goatty-expand-space
    bindkey -M $km '^M' goatty-expand-accept
    # Only plain Backspace (^?): ^H is Ctrl+Backspace (backward-kill-word).
    bindkey -M $km '^?' goatty-expand-backspace
  done
}

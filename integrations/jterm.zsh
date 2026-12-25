# New local JTerm tabs only. Keep scripts and nested Zsh sessions unchanged.
if [[ -o interactive && -t 0 && ${TERM_PROGRAM-} == JTerm && -z ${ZSH_EXECUTION_STRING-} &&
      -x "$HOME/.local/bin/jbash" && -r "$HOME/.config/jbash/interactive" &&
      $(/bin/ps -p "$PPID" -o comm=) == */JTerm.app/Contents/MacOS/JTerm ]]; then
    export SHELL="$HOME/.local/bin/jbash"
    exec "$SHELL" --noprofile --rcfile "$HOME/.config/jbash/interactive" -i
fi

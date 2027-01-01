# Completion

The [editor](line-editing.md) asks for candidates at the cursor. The [core parser](core.md) supplies tolerant context for incomplete input, including the active command, words, quote state and byte replacement span. Completion never evaluates the command being edited.

## Behavior and provider interface

- A request includes the raw editable buffer, cursor byte offset, replacement span, dialect, working directory, command and argument context. A candidate has a raw insertion value, optional display text, description and group, and a suffix policy for a separator, directory slash or no suffix. Insertion replaces only the requested span and applies rc quoting for its context. Display labels and candidate values remain distinct.
- Resolve registered command and subcommand providers before falling back to built-in command or path completion. Built-ins complete executables and functions in command position, paths in redirect arguments and regular word positions, and variable names in variable context. Static providers can describe flags, aliases, options that take values, and subcommands. Keep registration precedence, filtering, ordering and deduplication deterministic.
- `complete matching smart` adds fallbacks when no candidate matches the typed prefix exactly: a case-insensitive prefix, then the text anywhere in the candidate. A looser match never contributes a shared prefix. Tab inserts a sole match or shared prefix when appropriate. Ambiguous matches open a grouped menu with descriptions and keyboard navigation. Cancel leaves the buffer at its state when the menu opened. Invalidate pending requests when the cursor context changes. An external provider receives a structured request and returns framed data with bounded size and runtime. On failure, discard its response and allow fallback.
- Port command-specific data first. Support explicit, trusted adapters that invoke Bash or Zsh in their own processes. For Bash, map the request to the supported `COMP_*` state and capture candidates from registered completion functions. For Zsh, prototype capture of `compadd` results in a completion widget and map supported groups and descriptions. Translate only the context and result fields demonstrated by tests. Track supported script versions and features per adapter. Candidate values are inserted as rc data without evaluation.

## Bundled library

Ship definitions with rcrs and load them on demand in an empty interactive
config. User registrations take precedence. Maintain one rcrs definition per
command, using the best available Bash, Zsh, or Fish source for each part.
A definition includes flags, descriptions, option values, subcommands, and
the contexts that need dynamic data. Track the source revision, license, and
tested workflows for each port. [Fish completion definitions](https://fishshell.com/docs/current/cmds/complete.html) · [Zsh completion system](https://zsh.sourceforge.io/Doc/Release/Completion-System.html)

Bundled subprocess-backed providers require explicit directory trust through
`completion.trusted-directories`. The default is an empty list. The preference
stores canonical absolute directory paths in the user profile, and authorizes
each directory and its descendants using the canonical current working directory.
User-registered executable/Bash/Zsh providers are individually trusted extensions
that can run in any directory. Static metadata and passive local reads remain
available everywhere. Pytest marker discovery uses static configuration files;
plugins and `conftest.py` are never loaded by the bundled marker provider.
Git repository-override arguments such as `-C` and `--git-dir`, and Beads
override flags (`-C`, `--directory`, `--db`, `--database`, `--global`, and
global `-R`/`--remote`), use static fallback rather than extending authority
from the current directory.

Write the [bundled definitions](../../src/completion/catalog/README.md) in
rcrs. Keep flags, descriptions, and decisions about which candidates to
offer in the scripts. The host supplies parsed request fields, bounded
subprocess output, and local file access. Use the existing opt-in Bash and Zsh adapters
when a tested upstream function provides useful coverage. Consider a Fish
adapter only for workflows the native definitions and existing adapters
leave uncovered. The bundled library's core workflows work without another
shell installed. Completion uses local data by default, keeps the editor
responsive, and drops late results when the user resumes editing. In an
open menu, Ctrl-F filters the candidates by name, group, or description.
Enter inserts the selected candidate and Escape closes the menu.

| Wave | Commands and coverage |
| --- | --- |
| First | `git` subcommands, flags, branch names, remotes, and repository paths. `ssh` and `scp` flags, explicit host aliases from local SSH configuration, and local paths. |
| Local tools | `tmux` session, window, and pane targets. `rustup` profiles, installed toolchains, targets, and components. `rcrs` CLI options, dialects, tutorial arguments, and paths. |
| Unix utilities | Platform-aware Zsh option data, contextual operands, and bundled command delegation for 20 file, text, and disk utilities. See the [variant rules](../../src/completion/catalog/README.md#unix-utility-variants). |
| Host inventory, first ports | `perl` runtime switches, include directories, and script operands. `awk` and `gawk` option variants and local script paths. `jq` output modes, filters from files, and contextual operands for two-value options. |
| Dynamic CLI operands | `bd`, `gh`, `terraform`, `docker`, `cargo`, `brew`, and Flaws now query bounded local JSON or line output for issues, labels, memories, config keys, repositories, refs, workspaces, objects, packages, services, and instances. The Python stack adds local package, environment, kernel, marker, and version queries. AWS and `kubectl` remain intentionally deferred. |

Use pinned upstream fixtures for representative cases. Test a fresh config,
user overrides, missing optional commands, provider timeout and cancellation,
and quoting of candidates containing spaces, apostrophes, and metacharacters.
Track completed workflows rather than counting files in the library.

## Porting notes

| Workflow | Current coverage | Opportunity |
| --- | --- | --- |
| tmux target selectors | The catalog queries the selected server for session names and fully qualified window and pane targets after `-t`. | Zsh's `compset` and `compadd` can retain a typed selector segment, complete the next segment relative to it, and append `:` or `.` to continue. Candidate-specific replacement spans and configurable suffixes would make this reusable for tmux, SSH jump lists, and other compound values. |
| tmux socket names and paths | An explicit `-L` or `-S` is carried into local target queries. `-S` uses ordinary path fallback. | Add context-specific path filters and configurable roots for a socket-only source like Zsh's `_path_files` and socket directory lookup. |
| rustup option values and argument state | The catalog recognizes selected value-taking options, a quoted `'--profile=…'` word, and separate option/value arguments. An unquoted `=` is rc syntax. | The Unix option table now records arity, repeatability, and exclusions. Extend its argument scanner to nested subcommand trees before using it for rustup and similar CLIs. |
| Delegation inside a command argument | The Unix catalog completes bundled commands inside `find -exec`, including their option values. `rustup run TOOLCHAIN COMMAND` and `rcrs -c` still use ordinary fallback. | Expose delegated completion to registered providers. Add a replacement mapping for embedded source strings and share delegation with rustup and tmux. |
| Unix utility variants | The catalog checks the selected executable's version when completing flags. Unknown implementations start with common flags. | Cache probe results by executable identity if repeated completion becomes slow. BusyBox applets and releases whose option sets differ within the same implementation would benefit from capability-specific detection. |
| Unix operand sources | `find` offers file types, directory-only roots and local account names. The Unix engine can also supply filesystem types, common symbolic modes and date specifiers. | Add system-backed account discovery and richer operand grammars, including the sed command language and full symbolic mode expressions. |
| Perl module and interpreter arguments | `perl` completes runtime flags, include directories, and first-operand script paths. After the script, ordinary path completion resumes. | Zsh's `_perl_modules` searches interpreter module paths and continues into `Module::Name` segments. Support a bounded module index and attached-value insertion before porting it. Delegating arguments to a script selected at runtime needs a separate provider lookup. |
| GNU Awk search paths | `awk` separates POSIX flags from GNU extensions and completes `-f`, `--include`, and `--load` with local paths. | Zsh also searches `AWKPATH` and `AWKLIBPATH`, groups matches by source, and filters dynamic libraries by extension. Add reusable path roots, extension filters, and request environment access before extending those operands. |
| Options with multiple operands | `jq --slurpfile NAME FILE` and `--rawfile NAME FILE` now advance from a variable name to a filename. `--arg` and `--argjson` consume two operands without suggesting files. | Treating argument shapes as ordered actions closes a gap in one-word option parsing. jq filter expressions and variable names still need language-aware completion. |
| JSON-backed dynamic operands | `comp-json-field` projects scalar fields from command JSON and `comp-json-keys` handles top-level object keys. The first users are GitHub CLI, Terraform, Cargo, and Homebrew; Docker and Flaws use bounded line/JSON queries as appropriate. | A typed provider result would make projections, error handling, cache lifetimes, and stale-data behavior explicit. Query caching should be opt-in and scoped to the working directory, command path, and relevant options. |
| Literal option prefixes in rc | Porting exposed that values such as Terraform's `-chdir=` and wildcard-bearing prefixes must be quoted so the rc parser does not treat them as syntax. | Add a literal-token helper or clearer diagnostics for completion definitions, reducing incidental parser knowledge in catalog authors. |
| Python CLI families | The port uses generated or documented command trees for `uv`, `pip`, Ruff, Poetry, and pre-commit, with smaller native definitions for Python, IPython, Jupyter, pytest, pipx, Conda/Mamba, and pyenv. | A reusable adapter for Click/Typer/Argparse/Clap-generated completion metadata would reduce hand-maintained option drift while preserving native rcrs insertion and fallback behavior. |
| Python project context | Package managers expose different local sources: installed distributions, virtual environments, kernelspecs, pytest markers, and interpreter versions. | Add a shared cache and project-context key so repeated queries during one editing session do not repeatedly start Python processes or reload plugin-heavy tools. |
| Contexts that accept only specific values | The Unix port can suppress filename fallback in typed option contexts. A missing tmux server or rustup still uses the existing file fallback. | Expose suppression to user-defined providers, as Fish does with `--no-files`, while preserving fallback when a provider yields no usable response. |

## Zsh completion inventory on the development host

Snapshot from December 6, 2026 on macOS 27.2.1. Interactive login sessions
initialized the user's normal completion configuration. The system Zsh 5.9
and Homebrew Zsh 5.9.2 returned the same registration and availability lists.
Reinitializing Zsh with `compinit -D` found the same exact registrations without
using the completion dump. The counts describe this snapshot and serve as a
porting backlog. The bundled catalog tracks this first batch alongside the
existing ports.

The exact list comes from Zsh's `_comps` associative array after startup.
Each command name was checked against the refreshed Zsh `commands` table,
then builtins, functions, and aliases. Availability means the name resolves
in that session. No command needed to be executed to check availability, so
system launchers and toolchain shims count if they are on `PATH`. Names that
share a completion function are listed individually. The pattern tables
come from `_patcomps` and `_postpatcomps`; their matches use installed
executable basenames and resolved paths. In a Zsh login session, use
`print -rl -- ${(ok)_comps}` for the exact keys and `whence -p -- NAME` to
check a command's executable.

### Exact completions with a matching executable (380)

```text
ag alias apachectl apropos arp at atq atrm awk base64 basename bash bat batch bg bison
brctl brew bsdtar buildhash bunzip2 bzcat bzegrep bzfgrep bzgrep bzip2 bzip2recover c++
caffeinate cal calendar cat cc cd certtool chezmoi chflags chfn chgrp chmod chown chpass
chroot chsh cksum clang clang++ clear cmp codex column comm command compress cp cpio
crontab csh csplit ctags cu curl cut dash date dd defaults delta df diff diff3 diffstat
dig dmesg dtrace dtruss du dust ed egrep env erb etags ex expand false fc fd fg fgrep
find findaffix finger flex flex++ fmt fold fs_usage fuser g++ gcc gcore gem getconf
getopt getopts gh git gitk grep groups gunzip gzcat gzip hash hdiutil head herdr hexdump
host hostname htop icombine iconv id ifconfig ijoin infocmp install iostat irb ispell
jar jarsigner java javac javadoc javap jdb jobs join jot jq just keytool kill killall
ksh ktrace last less lldb llvm-g++ llvm-gcc ln locale localedef locate logger logname
look lp lpadmin lpinfo lpoptions lpq lpr lprm lpstat ls lsof lz4 lz4c lz4cat lzcat lzma
mail mailx make man md5 md5sum mdfind mdls mdutil mkdir mkfifo mknod mktemp mount
munchlist mv nc ncal netstat networksetup newgrp nice nl nm nohup npm nslookup nvram
objdump od open opencode osascript otool pandoc passwd paste patch pax pbcopy pbpaste
pdfinfo perl perldoc pfctl pgrep ping ping6 pkill plutil pn pnpm policytool postconf
postqueue postsuper pr printenv printf prove ps rake ranlib read readlink renice rg
rgbasm rgbfix rgbgfx rgblink ri rm rmdir rmic rmid rmiregistry route rsync ruby rustup
rview rvim say sc_usage scp screen script scselect scutil sed seq serialver sftp sh sha1
sha1sum sha224sum sha256 sha256sum sha384 sha384sum sha512 sha512sum shasum showmount
shutdown slogin softwareupdate sort split sqlite3 ssh ssh-add ssh-agent ssh-copy-id
ssh-keygen ssh-keyscan starship stat stdbuf strings strip stty su sudo sum sw_vers swift
swiftc sync sysctl system_profiler tail talk tar tcpdump tcsh tee tidy time timeout tmux
tofu top touch tput tr traceroute trash tree tree-sitter true truncate tryaffix tty type
ulimit umount unalias uname uncompress unexpand uniq units unlz4 unlzma unxz unzip
uptime vi view vim vimdiff visudo w wait wc what whatis whereis which who whoami whois
wrangler write xargs xattr xcode-select xmllint xsltproc xxd xz xzcat zcat zdump zed
zegrep zfgrep zgrep zip zipinfo zsh
```

### Additional installed names matched by patterns (20)

```text
c++-16 g++-16 gcc-16 gcc-ar-16 gcc-nm-16 gcc-ranlib-16 pdftoppm pip3 pip3.13 pip3.15
pydoc3 pydoc3.13 pydoc3.15 python3 python3.13 python3.15 shasum5.34 tiff2icns tiffutil
zforce
```

### Completion targets supplied by Zsh or its startup files (95)

These names resolve as a builtin, function, or alias without a same-name executable.

```text
- (builtin) . (builtin) .zpy_ui_help (function) .zpy_ui_mkbin (function) _arguments
(function) a8 (function) activate (function) add-zsh-hook (function) autoload (builtin)
bindkey (builtin) builtin (builtin) chdir (builtin) compadd (builtin) compdef (function)
da8 (function) declare (builtin) dirs (builtin) disable (builtin) disown (builtin)
echotc (builtin) echoti (builtin) emulate (builtin) enable (builtin) envin (function)
envout (function) eval (builtin) exec (builtin) export (builtin) float (builtin)
functions (builtin) history (builtin) integer (builtin) let (builtin) limit (builtin)
local (builtin) noglob (builtin) pipa (function) pipac (function) pipacs (function) pipc
(function) pipcheckold (function) pipcs (function) pipi (function) pips (function) pipup
(function) pipz (function) popd (builtin) print (builtin) prunevenvs (function) pushd
(builtin) pypc (function) r (builtin) readonly (builtin) rehash (builtin) reqshow
(function) run-help (alias) sched (builtin) set (builtin) setopt (builtin) shift
(builtin) source (builtin) strftime (builtin) times (builtin) trap (builtin) ttyctl
(builtin) typeset (builtin) unfunction (builtin) unhash (builtin) unlimit (builtin)
unset (builtin) unsetopt (builtin) vared (builtin) venvs_path (function) vlauncher
(function) vpy (function) vpypyright (function) vpyshebang (function) vpysublp
(function) vpyvscode (function) vrun (function) whence (builtin) where (builtin)
whichpyproj (function) zargs (function) zcalc (function) zcompile (builtin) zf_chmod
(builtin) zf_ln (builtin) zf_mkdir (builtin) zf_rm (builtin) zle (builtin) zmodload
(builtin) zparseopts (builtin) zpy (function) zstyle (builtin)
```

### Exact completions without a command available on this host (1215)

```text
5g 5l 6g 6l 8g 8l Mail Mosaic SuSEconfig a2dismod a2dissite a2enmod a2ensite a2ps aaaa
aap abcde ack ack-grep ack-standalone ack2 acpi acpitool acroread adb
add-zle-hook-widget admin ali amaya analyseplugin animate anno ansible ansible-config
ansible-console ansible-doc ansible-galaxy ansible-inventory ansible-playbook
ansible-pull ansible-vault ant antiword aodh aoss apache2ctl aplay apm appletviewer apt
apt-cache apt-cdrom apt-config apt-file apt-get apt-mark apt-move apt-show-versions
aptitude apvlv arduino-ctags arecord arena arping asciidoctor asciinema ash attr augtool
auto-apt avahi-browse avahi-browse-domains avahi-resolve avahi-resolve-address
avahi-resolve-host-name axi-cache b2sum barbican base32 basenc baz beadm beep bibtex
bmake bogofilter bogotune bogoutil bpython bpython-gtk bpython-urwid bpython2
bpython2-gtk bpython2-urwid bpython3 bpython3-gtk bpython3-urwid bsdconfig bsdgrep
bsdinstall btdownloadcurses btdownloadgui btdownloadheadless btlaunchmany
btlaunchmanycurses btmakemetafile btreannounce btrename btrfs bts btshowmetainfo bttrack
bug burst bzr cabal catchsegv ccal cdbs-edit-patch cdc cdcd cdr cdrdao cdrecord
ceilometer cftp chage chattr chcon chimera chkconfig chkstow choom chrt ci cifsiostat
cinder ckeygen clay cloudkitty clusterdb co code comb combine combinediff comp composer
composer.phar composite conch config.status configure convert coreadm cowsay cowthink
cplay cpupower createdb createuser crsh cryptsetup cscope cssh csup ctags-exuberant
ctags-universal cvs cvsup cygcheck cygcheck.exe cygpath cygpath.exe cygrunsrv
cygrunsrv.exe cygserver cygserver.exe cygstart cygstart.exe dak darcs dbus-launch
dbus-monitor dbus-send dch dchroot dchroot-dsa dconf dcop dcopclient dcopfind dcopobject
dcopref dcopstart dcut debchange debcheckout debdiff debfoster deborphan debsign debsnap
debuild designate devtodo dhclient dhclient3 dhcpinfo dict dillo dircmp display dist
django-admin django-admin.py dkms dladm dlocate dmake dmidecode dnf dnf-2 dnf-3 doas
domainname dos2unix dosdel dosread dpatch-edit-patch dpkg dpkg-buildpackage dpkg-cross
dpkg-deb dpkg-query dpkg-reconfigure dpkg-repack dpkg-source dput drill dropbox dropdb
dropuser dscverify dsh dumpadm dumper dumper.exe dupload dvibook dviconcat dvicopy
dvidvi dvipdf dvips dviselect dvitodvi dvitype dwb e2label eatmydata ecasound elfdump
elinks enscript entr eog epdfview epsffit espeak ethtool eu-nm eu-objdump eu-readelf
eu-strings eview evim evince explodepkg express extcheck extractres fakeroot fc-list
fc-match feh fetch fetchmail ffmpeg figlet filterdiff findmnt fink firefox fixdlsrps
fixfmps fixmacps fixpsditps fixpspps fixscribeps fixtpps fixwfwps fixwpps fixwwps flac
flipdiff flist flists flowadm fmadm fmttest fnext folder folders fortune forw fprev free
freebsd-make freebsd-update freezer fsh fstat ftp fusermount fw_update fwhois galeon
gawk gb2sum gbase32 gbase64 gbasename gcat gccgo gchgrp gchmod gchown gchroot gcksum
gcmp gcomm gcp gcut gdate gdb gdd gdf gdiff gdu geany gegrep genisoimage genv get getafm
getclip getclip.exe getent getfacl getfacl.exe getfattr getmail gex gexpand gfgrep gfind
gfmt gfold ggetopt ggrep ggv ghead ghostscript ghostview gid ginstall git-annex
git-buildpackage git-lfs gjoin glance gln global glocate gls gm gmake gmd5sum gmkdir
gmkfifo gmknod gmktemp gmplayer gmv gnl gnocchi gnome-gv gnumfmt gnupod_INIT
gnupod_INIT.pl gnupod_addsong gnupod_addsong.pl gnupod_check gnupod_check.pl
gnupod_search gnupod_search.pl gnutls-cli gnutls-cli-debug gnutls-serv god gofmt gpasswd
gpaste gpatch gpg gpg-zip gpg2 gpgv gphoto2 gprintenv gprof gqview gradle gradlew grail
greadlink grep-excuses grepdiff grm grmdir groff groupadd groupdel groupmod growisofs gs
gsbj gsdj gsdj500 gsed gseq gsettings gsha1sum gsha224sum gsha256sum gsha384sum
gsha512sum gshred gshuf gslj gslp gsnd gsort gsplit gstat gstdbuf gstrings gstty gsum
gtac gtail gtar gtee gtimeout gtouch gtr gtty guilt guilt-add guilt-applied guilt-delete
guilt-files guilt-fold guilt-fork guilt-header guilt-help guilt-import
guilt-import-commit guilt-init guilt-new guilt-next guilt-patchbomb guilt-pop guilt-prev
guilt-push guilt-rebase guilt-refresh guilt-rm guilt-series guilt-status guilt-top
guilt-unapplied guname gunexpand guniq guptime gv gview gvim gvimdiff gwc gwho gxargs
gzegrep gzfgrep gzgrep gzilla hd heat help hilite hotjava hwinfo iceweasel iconvconfig
identify ifdown iftop ifup import inc includeres inetadm info initctl initdb insmod
install-info installpkg interdiff invoke-rc.d ionice ip ip6tables ip6tables-restore
ip6tables-save ipadm ipfw ipkg ipsec ipset iptables iptables-restore iptables-save
ironic irssi isag iwconfig jadetex jail javah jexec jls joe kdeconnect-cli kdump
keystone kfmclient killall5 kioclient kldload kldunload knock konqueror kpartx kpdf
ksh88 ksh93 kvno lastb latex latexmk ldap ldconfig ldconfig.real ldd lftp lha light
lighty-disable-mod lighty-enable-mod links links2 lintian lintian-info linux
llvm-objdump llvm-otool loadkeys losetup lsattr lsblk lscfg lsdev lsdiff lslv lsmod lsns
lspv lsusb lsvg ltrace lua luarocks lynx lz4c32 lzop m-a mac2unix madison magnum
make-kpkg makeinfo makepkg manage.py manila mark mat mat2 matlab mattrib mcd mcopy md2
md4 mdadm mdel mdeltree mdir mdu members mencal mere merge mergechanges metaflac mformat
mgv mhfixmsg mhlist mhmail mhn mhparam mhpath mhshow mhstore mii-tool mistral mixerctl
mkisofs mksh mkshortcut mkshortcut.exe mktunes mktunes.pl mkzsh mkzsh.exe mlabel mlocate
mmd mmm mmount mmove modinfo modprobe module module-assistant mogrify monasca
mondoarchive montage moosic mosh mozilla mozilla-firefox mozilla-xremote-client mpc
mplayer mpstat mr mrd mread mren msgchk mt mtn mtoolstest mtr mtype mupdf murano mush
mutt mvim mx mysql mysqladmin mysqldiff mysqldump mysqlimport mysqlshow nail
native2ascii nautilus nawk ncftp ncl nedit nedit-nc netcat netrik netscape neutron new
next nginx ngrep nkf nmap nmblookup nmcli nocorrect nova ns nsenter ntalk numfmt nvim
odme odmget odmshow ogg123 oggdec oggenc ogginfo oksh okular openstack opera opera-next
opkg opusdec opusenc opusinfo osc p4 p4d pack packf parsehdlist pbuilder pcat pcp-htop
pcred pdf2dsc pdf2ps pdffonts pdfimages pdfjadetex pdflatex pdfopt pdftex pdftexi2dvi
pdftk pdftopbm pdftops pdftotext pdksh perf pfexec pfiles pflags pg_config pg_ctl
pg_dump pg_dumpall pg_isready pg_restore pg_upgrade php pick picocom pidof pidstat pigz
pine pinef pinfo piuparts pkg pkg-config pkg_add pkg_create pkg_delete pkg_info pkgadd
pkgin pkginfo pkgrm pkgtool pldd pmake pman pmap pmcat pmdesc pmeth pmexp pmfunc pmload
pmls pmpath pmvers podgrep podpath podtoc poetry poff pon portaudit portlint portmaster
portsnap postgres postmaster powerd prev procstat prompt prs prstat prt prun ps2ascii
ps2epsi ps2pdf ps2pdf12 ps2pdf13 ps2pdf14 ps2pdfwr ps2ps psbook pscp pscp.exe psed psig
psmerge psmulti psnup psql psresize psselect pstack pstoedit pstop pstops pstotgif
pswrap ptree ptx pump putclip putclip.exe pv pwait pwdx pwgen pyhtmlizer qdbus qiv
qtplay querybts quilt rar rc rcctl rclone rcp rcs rcsdiff rdesktop readelf readshortcut
readshortcut.exe rebootin refile reindexdb reload removepkg remsh repl reportbug
reprepro restart retawq rgrep rgview rgvim rlogin rmadison rmd160 rmdel rmf rmm rmmod
rpm rpmbuild rpmkeys rpmquery rpmsign rpmspec rpmverify rrdtool rsh rtin rubber
rubber-info rubber-pipe ruby-mri rup rusage rwho rxvt s2p sact sadf sahara sar savecore
sbuild scan sccs sccsdiff schedtool schroot scl scons scriptreplay seaf-cli senlin
service setfacl setfacl.exe setfattr setpriv setsid setxkbmap sha512t256 show showchar
shred shuf signify sisu skein1024 skein256 skein512 skipstone slabtop slitex slocate
slrn smartctl smbclient smbcontrol smbstatus smit smitty snoop soa socket sockstat sortm
spamassassin splitdiff sqlite sqsh sr srptool ss sshfs star start status stg stop stow
strace strace64 strongswan subl sudoedit surfraw sv svcadm svccfg svcprop svcs svn
svn-buildpackage svnadmin svnadmin-static svnlite svnliteadmin swaks swanctl sysclean
sysmerge syspatch sysrc systat sysupgrade tac tacker tardy tcp_open tcptraceroute tda
tdd tde tdr telnet tex texi2any texi2dvi texi2pdf texindex tg tin tkconch tkinfo tla
tload todo todo.sh toilet totdconfig tpb tpkg-debarch tpkg-install tpkg-install-libc
tpkg-make tpkg-update tracepath tracepath6 transmission-remote trial trove truss tunctl
tune2fs tunes2pod tunes2pod.pl twidge twist twistd txt uml_mconsole uml_moo uml_switch
unace unget unison unix2dos unix2mac unpack unpigz unrar unshare unwrapdiff
update-alternatives update-rc.d upgradepkg urpme urpmf urpmi urpmi.addmedia
urpmi.removemedia urpmi.update urpmq urxvt urxvt256c urxvt256c-ml urxvt256c-mlc
urxvt256cc urxvtc usbconfig uscan useradd userdel usermod vacuumdb val valgrind
vcs_info_hookadd vcs_info_hookdel vim-addons virsh virt-admin virt-host-validate
virt-pki-validate virt-xml-validate vitrage vmctl vmstat vncserver vncviewer
vorbiscomment vpnc vpnc-connect vserver w3m wajig wanna-build watch watcher wget whom
wiggle wipefs wodim wpa_cli www xauth xautolock xclip xdpyinfo xdvi xelatex xetex xev
xfd xfig xfontsel xfreerdp xhost xinput xkill xli xloadimage xlsatoms xlsclients xml
xmlstarlet xmms2 xmodmap xmosaic xon xournal xpdf xping xprop xrandr xrdb
xscreensaver-command xset xsetbg xsetroot xterm xtightvncviewer xtp xv xview xvnc4viewer
xvncviewer xwd xwininfo xwit xwud yafc yash yast yast2 ypbind ypcat ypmatch yppasswd
yppoll yppush ypserv ypset ypwhich ypxfr ytalk yum yumdb zcp zdb zdelattr zeal zen
zf_chgrp zf_chown zf_mv zf_rmdir zfs zgetattr zlistattr zln zlogin zmail zmv zone
zoneadm zpool zpty zsetattr zsh-mime-handler zsocket zstat ztodo zun zxpdf zypper
```

### Non-command completion contexts (80)

These registrations apply to syntax such as parameter values or redirections.

```text
-array-value- -assign-parameter- -brace-parameter- -command- -command-line- -condition-
-default- -equal- -first- -math- -parameter- -redirect- -redirect-,-default-,-default-
-redirect-,<,bunzip2 -redirect-,<,bzip2 -redirect-,<,compress -redirect-,<,gunzip
-redirect-,<,gzip -redirect-,<,uncompress -redirect-,<,unxz -redirect-,<,xz
-redirect-,>,bzip2 -redirect-,>,compress -redirect-,>,gzip -redirect-,>,xz -subscript-
-tilde- -value- -value-,-default-,-command- -value-,-default-,-default-
-value-,ADB_TRACE,-default- -value-,ANDROID_LOG_TAGS,-default-
-value-,ANDROID_SERIAL,-default- -value-,ANSIBLE_INVENTORY_ENABLED,-default-
-value-,ANSIBLE_STDOUT_CALLBACK,-default- -value-,ANT_ARGS,-default-
-value-,CFLAGS,-default- -value-,CPPFLAGS,-default- -value-,CXXFLAGS,-default-
-value-,DISPLAY,-default- -value-,GREP_OPTIONS,-default- -value-,GZIP,-default-
-value-,LANG,-default- -value-,LANGUAGE,-default- -value-,LDFLAGS,-default-
-value-,LD_DEBUG,-default- -value-,LESS,-default- -value-,LESSCHARSET,-default-
-value-,LOOPDEV_DEBUG,-default- -value-,LPDEST,-default- -value-,MPD_HOST,-default
-value-,P4CLIENT,-default- -value-,P4MERGE,-default- -value-,P4PORT,-default-
-value-,P4USER,-default- -value-,PERLDOC,-default- -value-,PRINTER,-default-
-value-,PROMPT,-default- -value-,PROMPT2,-default- -value-,PROMPT3,-default-
-value-,PROMPT4,-default- -value-,PS1,-default- -value-,PS2,-default-
-value-,PS3,-default- -value-,PS4,-default- -value-,RPROMPT,-default-
-value-,RPROMPT2,-default- -value-,RPS1,-default- -value-,RPS2,-default-
-value-,SPROMPT,-default- -value-,TERM,-default- -value-,TERMINFO_DIRS,-default-
-value-,TZ,-default- -value-,VALGRIND_OPTS,-default- -value-,WWW_HOME,-default-
-value-,XML_CATALOG_FILES,-default- -value-,XZ_DEFAULTS,-default-
-value-,XZ_OPT,-default- -vared- -zcalc-line-
```

### Pattern registrations

An em dash indicates that no additional executable matched the pattern in this snapshot.

| Pattern | Provider | Additional executable matches |
| --- | --- | --- |
| `*/(init\|rc[0-9S]#).d/*` | `_init_d` | — |
| `(p[bgpn]m*\|*top[bgpn]m)` | `_pbm` | `pdftoppm` |
| `(ruby\|[ei]rb)[0-9.]#` | `_ruby` | — |
| `(texi(2*\|ndex))` | `_texi` | — |
| `(tiff*\|*2tiff\|pal2rgb)` | `_tiff` | `tiff2icns`, `tiffutil` |
| `*/X11(\|R<4->)/*` | `_x_arguments` | — |
| `-value-,(ftp\|http(\|s))_proxy,-default-` | `_urls` | — |
| `-value-,*PATH,-default-` | `_dir_list` | — |
| `-value-,*path,-default-` | `_directories` | — |
| `-value-,LC_*,-default-` | `_locales` | — |
| `-value-,RUBY(LIB\|OPT\|PATH),-default-` | `_ruby` | — |
| `_*` | `_compadd` | — |
| `c++-*` | `_gcc` | `c++-16` |
| `g++-*` | `_gcc` | `g++-16` |
| `gcc-*` | `_gcc` | `gcc-16`, `gcc-ar-16`, `gcc-nm-16`, `gcc-ranlib-16` |
| `gem[0-9.]#` | `_gem` | — |
| `lua[0-9.-]##` | `_lua` | — |
| `php[0-9.-]` | `_php` | — |
| `pip[0-9.]#` | `_pip` | `pip3`, `pip3.13`, `pip3.15` |
| `pydoc[0-9.]#` | `_pydoc` | `pydoc3`, `pydoc3.13`, `pydoc3.15` |
| `python[0-9.]#` | `_python` | `python3`, `python3.13`, `python3.15` |
| `qemu(\|-system-*)` | `_qemu` | — |
| `shasum(\|5).*` | `_shasum` | `shasum5.34` |
| `yodl(\|2*)` | `_yodl` | — |
| `zf*` | `_zftp` | `zforce` |

## Implementation and acceptance

1. Implement parser context and an insertion test matrix. Cover an unfinished quote, text after the cursor, a pipeline's second command, redirect targets, variables, and filenames containing spaces, apostrophes, newlines or wildcard characters. Parsing the inserted source must recover the intended literal value. Define behavior for candidates with invalid UTF-8 before enabling path completion for them.
2. Add native fallback, a static command definition and an interactive menu. In a pseudo-terminal verify common prefixes, cycling, disambiguation, cancellation, and selecting a directory followed by another completion request.
3. Add the external-provider protocol and test a timeout, malformed response, a stale response, and a candidate resembling shell syntax. Prototype each foreign-shell adapter with one pinned, representative definition. Compare its candidates with the native shell for options, subcommands and quoted paths, and measure startup latency before committing to broader support.

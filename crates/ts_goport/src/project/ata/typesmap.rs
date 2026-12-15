//! Go `internal/project/ata/typesmap.go`.
//!
//! PORT: Go `map[string]string` literal. Here it is a text table that the
//! first use puts in a map: the literal is 20 KB of code. Go code only looks
//! keys up, so the order never reaches output.

use crate::project::ata::prelude::*;
use goport_cell::once::LazyLock;

// type safeListEntry struct {
// 	match   string
// 	exclude []any
// 	types   string
// }

// var typesMap = map[string]safeListEntry{
// 	"jquery": {
// 		match: `jquery(-(\\.?\\d+)+)?(\\.intellisense)?(\\.min)?\\.js$`,
// 		types: "jquery",
// 	},
// 	"WinJS": {
// 		match:   `^(.*\\/winjs-[.\\d]+)\\/js\\/base\\.js$`,
// 		exclude: []any{"^", 1, "/.*"},
// 		types:   "winjs",
// 	},
// 	"Kendo": {
// 		match:   `^(.*\\/kendo(-ui)?)\\/kendo\\.all(\\.min)?\\.js$`,
// 		exclude: []any{"^", 1, "/.*"},
// 		types:   "kendo-ui",
// 	},
// 	"Office Nuget": {
// 		match:   `^(.*\\/office\\/1)\\/excel-\\d+\\.debug\\.js$`,
// 		exclude: []any{"^", 1, "/.*"},
// 		types:   "office",
// 	},
// 	"References": {
// 		match:   `^(.*\\/_references\\.js)$`,
// 		exclude: []any{"^", 1, "$"},
// 		types:   "",
// 	},
// 	"Datatables.net": {
// 		match: `^.*\\/(jquery\\.)?dataTables(\\.all)?(\\.min)?\\.js$`,
// 		types: "datatables.net",
// 	},
// 	"Ace": {
// 		match:   `^(.*)\\/ace.js`,
// 		exclude: []any{"^", 1, "/.*"},
// 		types:   "ace",
// 	},
// }

// Go: project/ata/typesmap.go:45 safeFileNameToTypeName
pub static SAFE_FILE_NAME_TO_TYPE_NAME: LazyLock<FxHashMap<&'static str, &'static str>> =
    LazyLock::new(|| {
        SAFE_FILE_NAMES
            .lines()
            .map(|line| line.split_once('=').unwrap_or((line, line)))
            .collect()
    });

/// The entries of `SAFE_FILE_NAME_TO_TYPE_NAME`: "file-name=type-name", or one
/// name when both are equal.
const SAFE_FILE_NAMES: &str = "\
accounting
ace.js=ace
ag-grid
alertify
alt
amcharts.js=amcharts
amplify=amplifyjs
angular
angular-bootstrap-lightbox
angular-cookie
angular-file-upload
angularfire
angular-gettext
angular-google-analytics
angular-local-storage
angularLocalStorage
angular-scroll
angular-spinner
angular-strap
angulartics
angular-toastr
angular-translate
angular-ui-router
angular-ui-tree
angular-wizard
async
atmosphere
aws-sdk
aws-sdk-js=aws-sdk
axios
backbone
backbone.layoutmanager
backbone.paginator
backbone.radio
backbone-associations
backbone-relational
backgrid
Bacon=baconjs
benchmark
blazy
bliss=blissfuljs
bluebird
body-parser
bootbox
bootstrap
bootstrap-editable=x-editable
bootstrap-maxlength
bootstrap-notify
bootstrap-slider
bootstrap-switch
bowser
breeze
browserify
bson
c3
canvasjs
chai
chalk
chance
chartist
cheerio
chokidar
chosen.jquery=chosen
chroma=chroma-js
ckeditor.js=ckeditor
cli-color
clipboard
codemirror
colors
commander
commonmark
compression
confidence
connect
Control.FullScreen=leaflet.fullscreen
cookie
cookie-parser
cookies
core=core-js
core-js
crossfilter
crossroads
css
ct-ui-router-extras=ui-router-extras
d3
dagre-d3
dat.gui=dat-gui
debug
deep-diff
Dexie=dexie
dialogs=angular-dialog-service
dojo.js=dojo
doT=dot
dragula
drop
dropbox=dropboxjs
dropzone
Dts Name
dust-core=dustjs-linkedin
easeljs
ejs
ember
envify
epiceditor
es6-promise
ES6-Promise=es6-promise
es6-shim
expect
express
express-session
ext-all.js=extjs
extend
fabric=fabricjs
faker
fastclick
favico=favico.js
featherlight
FileSaver
fingerprint=fingerprintjs
fixed-data-table
flickity.pkgd=flickity
flight
flow=flowjs
Flux=flux
formly=angular-formly
foundation
fpsmeter
fuse
generator=yeoman-generator
gl-matrix
globalize
graceful-fs
gridstack
gulp
gulp-rename
gulp-uglify
gulp-util
hammer=hammerjs
handlebars
hasher
he
hello.all=hellojs
highcharts.js=highcharts
highlight=highlightjs
history
History=history
hopscotch
hotkeys=angular-hotkeys
html2canvas
humane
i18next
icheck
impress
incremental-dom
Inquirer=inquirer
insight
interact=interactjs
intercom=intercomjs
intro=intro.js
ion.rangeSlider
ionic
is=is_js
iscroll
jade
jasmine
joint=jointjs
jquery
jquery.address
jquery.are-you-sure
jquery.blockUI
jquery.bootstrap.wizard
jquery.bootstrap-touchspin=bootstrap-touchspin
jquery.color
jquery.colorbox
jquery.contextMenu
jquery.cookie
jquery.customSelect
jquery.cycle.all=jquery.cycle
jquery.cycle2
jquery.dataTables
jquery.dropotron
jquery.fancybox.pack.js=fancybox
jquery.fancytree-all=jquery.fancytree
jquery.fileupload
jquery.flot=flot
jquery.form
jquery.gridster
jquery.handsontable.full=jquery-handsontable
jquery.joyride
jquery.jqGrid=jqgrid
jquery.mmenu
jquery.mockjax=jquery-mockjax
jquery.noty
jquery.payment
jquery.pjax
jquery.placeholder
jquery.qrcode
jquery.qtip=qtip2
jquery.raty=raty
jquery.scrollTo
jquery.signalR=signalr
jquery.simplemodal
jquery.timeago
jquery.tinyscrollbar
jquery.tipsy
jquery.tooltipster=tooltipster
jquery.transit
jquery.uniform
jquery.watch=watch
jquery-sortable
jquery-ui=jqueryui
js.cookie=js-cookie
js-data
js-data-angular
js-data-http
jsdom
jsnlog
json5
jspdf
jsrender
js-signals
jstorage
jstree
js-yaml
jszip
katex
kefir
keymaster
keypress
kinetic=kineticjs
knockback
knockout
knockout.mapping
knockout.validation
knockout-paging
knockout-pre-rendered
ladda
later
lazy=lazy.js
Leaflet.Editable=leaflet-editable
leaflet.js=leaflet
less
linq
loading-bar=angular-loading-bar
lodash
log4javascript
loglevel
lokijs
lovefield
lunr
lz-string
mailcheck
maquette
marked
math=mathjs
MathJax.js=mathjax
matter=matter-js
md5=blueimp-md5
md5.js=crypto-js
messenger
method-override
minimatch
minimist
mithril
mobile-detect
mocha
mock-ajax=jasmine-ajax
modernizr
Modernizr
moment
moment-range
moment-timezone
mongoose
morgan
mousetrap
ms
mustache
native.history=history
nconf
ncp
nedb
ng-cordova
ngDialog=ng-dialog
ng-flow-standalone=ng-flow
ng-grid
ng-i18next
ng-table
node_redis=redis
node-clone=clone
node-fs-extra=fs-extra
node-glob=glob
Nodemailer=nodemailer
node-mime=mime
node-mkdirp=mkdirp
node-mongodb-native=mongodb
node-mysql=mysql
node-open=open
node-optimist=optimist
node-progress=progress
node-semver=semver
node-tar=tar
node-uuid
node-xml2js=xml2js
nopt
notify
nouislider
npm
nprogress
numbro
numeral=numeraljs
nunjucks
nv.d3=nvd3
object-assign
oboe-browser=oboe
office=office-js
offline=offline-js
onsenui
OpenLayers.js=openlayers
openpgp
p2
packery.pkgd=packery
page
pako
papaparse
passport
passport-local
path=pathjs
pdfkit
peer=peerjs
peg=pegjs
photoswipe
picker.js=pickadate
pikaday
pixi=pixi.js
platform
Please=pleasejs
plottable
polymer
postal
preloadjs
progress
purify=dompurify
purl
q
qs
qunit
ractive
rangy-core=rangy
raphael
raven=ravenjs
react
react-bootstrap
react-intl
react-redux
ReactRouter=react-router
ready=domready
redux
request
require
restangular
reveal
rickshaw
rimraf
rivets
rx
rx.angular=rx-angular
sammy=sammyjs
SAT=sat
sax-js=sax
screenfull
seedrandom
select2
selectize
serve-favicon
serve-static
shelljs
should
showdown
sigma=sigmajs
signature_pad
sinon
sjcl
slick=slick-carousel
smoothie
socket.io
socket.io-client
sockjs=sockjs-client
sortable=angular-ui-sortable
soundjs
source-map
spectrum
spin
sprintf
stampit
state-machine
Stats=stats
store=storejs
string
string_score
strophe
stylus
sugar
superagent
svg=svgjs
svg-injector
swfobject
swig
swipe
swiper
system.js=systemjs
tether
three=threejs
through
through2
timeline=timelinejs
tinycolor
tmhDynamicLocale=angular-dynamic-locale
toaster=angularjs-toaster
toastr
tracking
trunk8
turf
tweenjs
TweenMax=gsap
twig
twix
typeahead.bundle=typeahead
typescript
ui=winjs
ui-bootstrap-tpls=angular-ui-bootstrap
ui-grid
uikit
underscore
underscore.string
update-notifier
url=jsurl
UUID=uuid
validator
vega
vex=vex-js
video=videojs
vue
vue-router
webtorrent
when
winston
wrench-js=wrench
ws
xlsx
xml2json=x2js
xmlbuilder-js=xmlbuilder
xregexp
yargs
yosay
yui
yui3=yui
zepto
ZeroClipboard=zeroclipboard
ZSchema-browser=z-schema
";

# BetterTask

Taskbar for Windows 11. Built with Rust.

Barra de tareas minimalista para Windows 11, escrita en Rust, con su menú de inicio, sus ajustes rápidos y su explorador de archivos. Sustituye a la original mientras está abierta.

## Instalar

1. Baja [`BetterTask-Instalador.exe`](https://github.com/kiotox/BetterTask/raw/main/instalador/BetterTask-Instalador.exe) y ábrelo.
2. Elige si quieres que se inicie con Windows y pulsa **Instalar**.

No pide permisos de administrador: se instala solo para tu usuario, en `%LOCALAPPDATA%\Programs\BetterTask`, con dos accesos en el menú de inicio: la barra y su configuración. El instalador no está firmado, así que Windows puede avisar de que no lo reconoce: **Más información** → **Ejecutar de todas formas**.

**Actualizar**: abre el instalador de la versión nueva; conserva los ajustes. Si usabas BetterTask desde otra carpeta sin instalar, la primera vez copia sus ajustes y deja esa carpeta como está.

**Desinstalar**: Configuración → Aplicaciones → Aplicaciones instaladas → BetterTask. Vuelve la barra de Windows y se quitan el programa, sus accesos y el inicio con Windows. Los ajustes se conservan, salvo que marques **Borrar también mis ajustes**.

Sin ventanas: `BetterTask-Instalador.exe --instalar --callado` (y, si se quiere, `--sin-inicio` o `--sin-abrir`), y `BetterTask.exe --desinstalar --callado` (y `--ajustes` para borrarlos).

## Uso

Ábrela desde el menú de inicio. Para cerrarla: clic derecho en un hueco de la barra → **Salir y recuperar la barra original**.

| Acción | Resultado |
| --- | --- |
| Clic en una aplicación | La abre (en ese monitor, si ella no recuerda otro), la trae al frente o la minimiza |
| Clic repetido con varias ventanas | Pasa de una a otra |
| Clic central | Abre otra ventana |
| Clic derecho en una aplicación | Lista de ventanas, abrir otra, cerrar, anclarla a la barra o quitarla |
| Soltar un programa o un acceso directo en la isla de aplicaciones | Lo añade a la barra |
| Ratón sobre una aplicación abierta | Vista previa de sus ventanas, con el nombre de la aplicación arriba; clic en una para ir a ella, y en la X de arriba a la derecha para cerrarla |
| Arrastrar una aplicación | La cambia de sitio, en los dos monitores. Esc o soltar lejos de la barra lo cancela |
| Arrastrar una isla por cualquier parte que no sea una aplicación (Inicio, reproductor, monitor, reloj, bordes) | La lleva a cualquier punto de su pantalla o, con «En los bordes», al borde más cercano. Alt suelta el imán y Esc la devuelve a su sitio |
| Clic en la carpeta (Explorador), «Explorador de archivos» en el menú de inicio propio, o Win+E | Abre el explorador de archivos propio. En Windows 11 26H2, Win+E necesita además su permiso en la configuración |
| Clic en Inicio, o tecla Windows | Menú de inicio propio |
| Botón ▶ del reproductor | Reproduce o pausa |
| Clic en el resto del reproductor | Tarjeta con anterior, pausa, siguiente, progreso y volumen de esa aplicación |
| Clic o arrastre en la línea de tiempo de la tarjeta | Va a ese punto al soltar; la rueda salta 5 segundos. Si la aplicación no lo permite, solo informa |
| Clic en el icono sobre la carátula | Trae al frente la aplicación que suena |
| Rueda sobre el reproductor | Volumen de esa aplicación, no el general |
| Clic en CPU / GPU / RAM | Historial de los últimos 3 minutos; otro clic lo cierra |
| Clic en la flecha ˄ | Aplicaciones en segundo plano; dentro, cada icono recibe los clics como en la barra original. El de Seguridad de Windows abre su aplicación; el de sonido, un panel solo de sonido (volumen, altavoces y volumen de cada programa), y se puede arrastrar a cualquier isla; el del micrófono, un panel para silenciarlo y elegir qué micrófono se usa. Los dos funcionan aunque la configuración rápida sea la de Windows. Se cierra con Esc, al pulsar fuera o al apartar el ratón. Los iconos se ordenan arrastrándolos |
| Clic en el icono de sonido, si está en una isla | Panel de sonido: volumen, altavoces y volumen de cada programa; la rueda cambia el general. Se arrastra a otra isla o, para quitarlo, de vuelta al desplegable. Esc o soltarlo lejos lo deja donde estaba |
| Clic en el icono de red | Configuración → Red e Internet |
| Clic derecho en un hueco | Añadir aplicación o acceso directo, configuración, restablecer la posición, Administrador de tareas, ver la original 15 s, salir |
| Ajustes / rueda encima | Panel de ajustes rápidos y notificaciones / volumen. El número es cuántas notificaciones hay |
| Clic en el reloj | Calendario de 7 días o de mes; su campana abre las notificaciones |

## Configuración

Se abre con clic derecho en un hueco de la barra → **Configuración de BetterTask…**, desde el menú de inicio o con `BetterTask.exe --configurar`. Cada cambio se aplica al momento. Con la barra cerrada también se puede usar: los cambios se ven al abrirla. Con el teclado: Tab y flechas para recorrerla, flechas a los lados para cambiar de valor y Espacio o Intro para pulsar.

Vienen todas las opciones activadas, salvo «Bloquear posición». Las islas vienen libres y el encendido, en el menú de inicio.

- **Tema**: como Windows, claro u oscuro.
- **Paleta**: Actual (la de siempre), Graphite, Arctic, Ocean, Aurora, Amber o Personalizada (color de fondo, acento, intensidad y opacidad). El texto se mantiene legible con cualquiera; con alto contraste mandan los colores de Windows.
- **Estilo visual**: Clásico, Acrílico o Liquid Glass. Los dos últimos imitan el cristal con transparencia, degradado y brillo, **sin desenfocar** lo de detrás; los paneles son opacos. Con los efectos de transparencia de Windows quitados se pintan sólidos.
- **Restaurar aspecto**: vuelve a la paleta Actual y al estilo Clásico.
- **Pantalla**: en todas, o solo en la que se elija por su nombre. En las demás no hay islas ni zona sensible, y la barra original sigue oculta. La barra enseña siempre las ventanas de todas las pantallas. Si se desconecta la elegida, pasa a la principal y vuelve con ella.

- **Tamaño**: pequeña (44 puntos de alto, 40 la clásica) o normal (56 y 48).

- **Barra flotante**: separada del borde, con iconos que crecen al pasar el ratón. Desactivada, la barra ocupa todo el ancho como la original.
- **Islas**: la barra flotante se reparte en tres: reproductor y monitor junto al borde izquierdo, Inicio y aplicaciones en el centro, y el resto junto al derecho. Si no hay nada que enseñar a la izquierda, quedan dos. Si falta sitio ceden, por este orden, el reproductor, el monitor, la posición del centro y los iconos. Desactivada, la barra va de una pieza.
- **Botón de encendido**: en el menú de inicio o en una de las tres islas; sin «Islas», en la barra. Donde esté, abre bloquear, suspender, cerrar sesión, reiniciar y apagar. Al llevarlo a una isla desaparece del menú de inicio.
- **Icono de sonido**: en el desplegable de las aplicaciones en segundo plano o en una de las islas. Su dibujo sigue el volumen general. También se cambia arrastrándolo.
- **Posición de las islas**: «Libres», donde se suelten, o «En los bordes», que las deja siempre pegadas al borde más cercano de los cuatro. Al volver a «Libres» regresan a donde estaban, salvo las que se hayan movido entretanto.
- **Bloquear posición**: las islas no se pueden arrastrar. **Restablecer posición**, en el clic derecho de la barra, devuelve a su sitio las de ese monitor.
- **Ocultar cuando una ventana la tape**: isla por isla. La que queda tapada se va por el borde más cercano (evitando los que dan a otro monitor) y deja allí una línea fina de su ancho; al llevar el ratón a esa línea vuelve. Funciona igual en los cuatro bordes. Las islas que están una junto a otra comparten línea y salen juntas. Con esta opción, las ventanas maximizadas usan toda la pantalla; sin ella se reserva sitio arriba o abajo, solo donde haya una isla pegada.
- **Vistas previas**: miniaturas en vivo de las ventanas de cada aplicación.
- **Monitor de rendimiento**: mide cada 3 segundos. Se para (muestra «–») si todas las barras están escondidas, la pantalla está apagada o hay algo a pantalla completa en cualquier monitor.
- **Reproductor**: lo que suena en Spotify, el navegador u otra aplicación que use los controles multimedia de Windows. Solo aparece si hay algo, y se estrecha o se quita antes que los iconos si falta sitio. Si no se encuentra el audio de la aplicación, su volumen sale atenuado.
- **Aplicaciones en segundo plano**: la flecha con los iconos de la bandeja del sistema. Usa siempre el tema de Windows, aunque la barra tenga otro, porque los iconos vienen dibujados para él.
- **Red**: icono de cable, de wifi (con la señal) o sin conexión. Cambia cuando Windows avisa.
- **Velocidad de la red**: bajada y subida bajo el icono, cada 3 segundos y con las mismas pausas que el monitor. Cuenta solo la tarjeta física, para no sumar dos veces el tráfico de una VPN.

Las animaciones se quitan si están desactivadas en Windows (Accesibilidad → Efectos visuales).

El orden elegido arrastrando se guarda en `BetterTask.orden`, junto al `.exe`; bórralo con la barra cerrada para volver al de Windows. Las aplicaciones cerradas conservan su sitio y las nuevas van al final. Los anclados de la barra original no cambian.

Las aplicaciones ancladas de partida, su orden inicial, la alineación y el tema se toman de Windows; con la barra clásica, también el color de énfasis. Lo elegido se guarda en `BetterTask.ini`, junto al `.exe`.

## Añadir aplicaciones a la barra

La barra enseña lo anclado en la de Windows, más lo que se añada aquí. Hay cuatro formas de añadir: clic derecho en un hueco → **Añadir aplicación o acceso directo…**; clic derecho en una aplicación del menú de inicio o en una abierta → **Anclar a la barra de tareas**; o soltar el archivo en la isla de aplicaciones. Para quitar: clic derecho → **Quitar de la barra de tareas**, también las que vienen de Windows.

De los accesos directos se guarda una copia en `BetterTask.accesos`, así conservan icono, argumentos y carpeta de trabajo aunque se borre el original. El mismo programa no se añade dos veces, salvo que sea un acceso directo con otros argumentos. Lo añadido y lo quitado se guarda en `BetterTask.anclados`, junto al `.exe`; los anclados de Windows no se tocan.

## Calendario

Se abre con el reloj. «7 días» enseña la semana en curso y «Mes», el mes entero, siempre desde el lunes; recuerda la última vista. Las flechas o la rueda cambian de periodo y «Hoy» vuelve. Con el teclado: flechas o Re Pág y Av Pág, Inicio para hoy, S para la semana, M para el mes, Tab e Intro para recorrerlo y Esc para cerrarlo. No tiene citas ni cuentas.

## Ajustes rápidos y notificaciones

Los abre el icono de ajustes de la barra, en un solo panel con dos pestañas. Win+A y Win+N siguen abriendo los de Windows. Con el teclado: Tab y flechas para recorrerlo, Intro para pulsar y Esc para cerrarlo.

- **Sonido**: volumen y silencio, salida de audio y volumen de cada programa. Windows no ofrece una forma documentada de cambiar de salida: se hace como otros programas de audio y, si una versión de Windows deja de admitirlo, se abre su página de Sonido.
- **Brillo**: uno por monitor, solo en los que lo admiten.
- **Botones**: solo salen los de lo que hay en este PC. Los que llevan una flecha abren la ventana o la página de Windows, porque no deja cambiarlos desde fuera: luz nocturna, no molestar, energía, proximidad y otros. **Editar botones** permite ordenarlos arrastrando y esconderlos.
- **Notificaciones**: agrupadas por aplicación, que se pliegan. Se cierra una, un grupo o todas. Pulsar una abre su aplicación, no la conversación o el correo exactos: eso solo lo puede hacer Windows, con **Las de Windows**. Se leen al abrir el panel, con el permiso de Windows (Privacidad → Notificaciones), y no se guardan ni se apuntan en ningún sitio. Sin permiso, el panel lo dice.
- **El número** se pone al día cuando aparece un aviso en pantalla y al abrir el panel, así que puede quedarse atrás con los avisos silenciosos.

Para volver a los de Windows, desactiva **Configuración rápida propia** en la configuración.

## Explorador de archivos (alfa)

Lo abren la carpeta de la barra, «Explorador de archivos» en el menú de inicio propio y Win+E (en Windows 11 26H2, Win+E solo si lo permites). Va en un proceso aparte: si falla, la barra sigue. Sus ventanas salen bajo el icono de la carpeta, junto a las del Explorador de Windows. Si no puede arrancar, se abre el de Windows y queda anotado en `BetterTask.log`.

- **Lateral**: Inicio, carpetas ancladas, Este equipo (se despliega, con el espacio de cada unidad) y Red, que solo se busca al abrirla.
- **Ver**: iconos muy grandes, grandes, medianos o pequeños, lista, detalles, mosaicos y contenido. **Ordenar**: por nombre, fecha, tipo o tamaño, y agrupar por lo mismo; los grupos se pliegan. Cada carpeta recuerda lo suyo. Las columnas se ensanchan arrastrando su borde.
- **Detalles** (Alt+Mayús+P): miniatura, tipo, tamaño, medidas, fechas y ubicación de lo elegido; con varios, cuántos son y cuánto suman.
- **Archivos**: cortar, copiar, pegar, cambiar nombre y borrar, con los botones o Ctrl+X, C, V, F2 y Supr. Lo hace Windows, con su ventana de progreso y su pregunta si un nombre ya existe. Supr lleva a la papelera; Mayús+Supr borra del todo y pregunta antes. Ctrl+Z deshace.
- **Arrastrar**: a otra carpeta, al lateral, a la ruta, a una pestaña, a otra ventana o a otro programa. Mueve en la misma unidad y copia entre unidades; Ctrl copia y Mayús mueve. Si te detienes sobre una carpeta, se abre.
- **Teclas**: Ctrl+T y Ctrl+W pestañas, Ctrl+L ruta, Ctrl+Mayús+N carpeta nueva, F5 actualizar, Alt+flechas moverse, Alt+Intro propiedades y Ctrl+rueda para cambiar de vista.

Para volver al de Windows, desactiva **Explorador de archivos propio** en la configuración. No cambia el explorador predeterminado. También se abre con `BetterTask.exe --archivos [carpeta]`; guarda sus opciones en `BetterTask-archivos.ini`, junto al `.exe`, y sus fallos en `BetterTask-archivos.log`.

**Win+E** es de Windows y no se puede quedar otro programa con él, así que la barra cambia lo que abre: mientras está abierta crea en `HKCU\Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command` la orden de abrir este explorador, solo para tu usuario. La quita al cerrarse, al fallar (el vigilante) o al desmarcar **Win+E abre el explorador propio** o **Explorador de archivos propio**, y Windows la olvida al cerrar la sesión o apagar el PC, aunque sea de golpe. Si esa orden ya es de otro programa, no la toca. También cambia lo que abre «ventana nueva» en el icono del Explorador de la barra original. 

Windows 11 26H2 (y 25H2 desde la compilación 26200) no hace caso de esa orden: ahí Win+E abre el Explorador de Windows **salvo que marques Permitir Win+E en Windows 26H2**, que viene sin marcar. Al marcarla, das permiso para añadir la letra `E` al valor `DisabledHotkeys` de `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced`, que pide al Explorador que no se quede Win+E; la barra registra entonces el atajo con `RegisterHotKey`. No hay gancho de teclado ni se leen pulsaciones. Conviene saber:

- Necesita **Iniciar con Windows**: sin él no se toca el valor, y al desactivarlo se devuelve.
- El Explorador solo lee el valor al arrancar: hace efecto **al volver a iniciar sesión**. BetterTask no reinicia el Explorador.
- Si cierras BetterTask, o falla varias veces seguidas, el proceso `BetterTask-vigilante.exe` se queda para que Win+E abra el Explorador, como siempre.
- Al desmarcar la opción o desinstalar se quita solo la `E` que puso BetterTask; las letras que ya hubiera, incluida una `E`, no se tocan. El Explorador recupera Win+E al volver a iniciar sesión. Tras **desinstalar**, y hasta entonces, Win+E no hace nada.
- Si finalizas a la vez la barra y el vigilante, Win+E no hace nada hasta que abras BetterTask o vuelvas a iniciar sesión.
- Microsoft no documenta ese valor: una actualización de Windows podría dejar de atenderlo, y cambiar ajustes del Explorador puede impedir la certificación en Microsoft Store.
- Si vuelves a una versión anterior a la 0.19.1, desmarca antes la opción.

## Atajos de Windows

La barra no cambia ninguno, salvo la tecla Windows sola y Win+E (en 26H2, con Win+E cambian también las combinaciones del Explorador que usan la E con la tecla Windows). Win+A, C, D, G, H, I, K, L, M, N, P, Q, R, S, V, X, Tab, punto, flechas, Mayús+S, Ctrl+D y Ctrl+flechas son de Windows. Win+1 a 9, Win+T y Win+B también, pero actúan sobre la barra original, que está escondida: los números siguen el orden de sus anclados, no el de esta barra, y T y B mueven el foco por algo que no se ve.

## Mover las islas

Cada monitor tiene sus tres islas y cada una se mueve dentro del suyo; sin «Islas», se mueve la barra flotante entera. La clásica no se mueve. Al acercarse, un imán suave la lleva a los bordes, al centro o a la línea de otra isla. No puede quedar fuera de la pantalla ni encima de otra: se aparta al hueco más cercano. En la mitad de arriba, los iconos crecen hacia abajo y las tarjetas y el menú se abren hacia abajo.

Los sitios se guardan en `BetterTask.posiciones`, junto al `.exe`, medidos desde el borde o el centro más cercano y por monitor: valen aunque cambien la resolución o la escala, y los de un monitor desconectado vuelven con él. Una isla devuelta a mano a su sitio de siempre se vuelve a repartir con las demás.

Los paneles de Windows (Win+A y Win+N) salen siempre donde él los pone.

## Menú de inicio

Se abre junto a la isla central, y con la tecla Windows en el monitor donde está el ratón. Pulsar Inicio en el otro monitor lo lleva allí. Escribe para buscar una aplicación (sin mayúsculas ni tildes; valen las iniciales) e Intro abre la señalada; la última fila busca lo escrito en los archivos. Con el teclado: flechas, Tab para cambiar de zona, Intro y Esc. Se cierra con la misma tecla o al pulsar fuera.

«Todas», «Anclado» y «Recientes» se extienden o se retraen pulsando su cabecera, o con Intro o Espacio al llegar a ella con el teclado; los demás aprovechan el sitio y se recuerda cómo quedaron. La búsqueda funciona aunque estén los tres retraídos.

- **Anclado**: clic derecho en una aplicación → **Anclar en Inicio** o **Desanclar de Inicio**, hasta 16; se ordenan arrastrando. Se guardan en `BetterTask.inicio`, junto al `.exe`, y no cambian las de Windows.
- **Clic derecho**: abrir, ejecutar como administrador, abrir la ubicación y anclar en Inicio o en la barra. Las de la Tienda no tienen la segunda ni la tercera.
- **Recientes**: los últimos archivos, de la lista de Windows. No se guardan, y no salen si están desactivados en Configuración.
- **Encendido**: suspender, cerrar sesión, reiniciar y apagar piden una segunda pulsación. El botón se puede llevar a una isla.

La lista de aplicaciones y sus iconos se guarda en `BetterTask.aplicaciones` y se pone al día cada vez que se abre el menú; se puede borrar.

La tecla Windows se escucha sin gancho de teclado: Windows avisa después de cada pulsación y solo se mira si es esa tecla y si hubo otra en medio; nada se guarda. En un juego, un vídeo o cualquier programa a pantalla completa abre también el menú propio y saca las islas de esa pantalla, por encima: se puede abrir otro programa o cambiar de ventana. Se esconden al volver al juego, con Esc o al dejar de usarlas, y el juego vuelve a tener el teclado. Acercar el ratón al borde no las saca. Al elegir una ventana ya abierta, la barra mira si Windows la ha puesto delante y, si no, lo intenta de otras formas (con el menú de Windows abierto, lo cierra). Si el juego está siempre encima de todo, la ventana elegida también lo está mientras se usa. Del juego no se lee ni se toca nada. Si el juego no admite atajos mientras está delante, sale el menú de Windows. Para que en los juegos salga siempre el de Windows, desactiva **También en los juegos**. Con un programa abierto como administrador delante sale el de Windows, porque él no avisa de la tecla. Para volver siempre al de Windows, desactiva **Menú de inicio propio** en la configuración.

## Iniciar con Windows

Se activa en la configuración, en **Comportamiento**: **Iniciar con Windows**. Pone o quita dos cosas con la ruta de este `.exe` (si mueves la carpeta, vuelve a activarlo): el valor `BetterTask` en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` y la tarea programada `BetterTask`, solo para tu usuario y sin permisos de administrador. La tarea la abre nada más iniciar sesión, porque Windows puede tardar muchos segundos en atender ese valor; el valor queda de respaldo, y si las dos la abren, la segunda se cierra sola. También se puede desactivar en el Administrador de tareas → Aplicaciones de arranque: entonces la tarea tampoco la abre. Aun así, la barra de Windows puede verse un instante. Al arrancar espera hasta 90 segundos a que exista la barra original; si no aparece, no se abre y lo apunta en `BetterTask.log`.

## Si algo sale mal

Un segundo proceso, `BetterTask-vigilante.exe` (una copia del programa que la barra crea a su lado), espera dormido. Si la barra se cierra a la fuerza o falla, la vuelve a abrir; si falla cuatro veces seguidas, cada una antes de un minuto, o si sales desde el menú, devuelve la original. Si se cierra él, la barra lo repone. Para cerrarla del todo: clic derecho, **Salir y recuperar la barra original**. Si se cierran los dos a la vez, no queda nadie para recuperarla: abre `BetterTask.exe`. Si aun así no aparece, ejecuta `BetterTask.exe --restore` o reinicia el Explorador. Aparte de «Iniciar con Windows» y de Win+E, que se deshace al cerrar, no se guarda ningún cambio en los ajustes de Windows: el espacio de las ventanas maximizadas se ajusta solo durante la sesión y se devuelve al salir.

Las ventanas que Windows acopla a un lado o a una esquina también llegan hasta donde acaba el espacio libre, aunque él siga contando con el sitio de su barra.

`BetterTask.exe --quit` cierra la barra desde la consola.

## Límites actuales

- Los iconos en segundo plano se reciben con una ventana propia que los reenvía a la barra original, sin entrar en otros programas. Algunas aplicaciones que ya estaban abiertas no vuelven a mandar su icono; se toman de la lista de iconos de Windows, comprobando con la barra original que siguen ahí. En esos, hasta que se reinicie la aplicación con esta barra abierta, el clic izquierdo abre la aplicación y el derecho ofrece verla en la barra original, porque su menú propio no se puede abrir desde aquí.
- El Explorador sigue funcionando debajo (hace falta para el escritorio y las notificaciones), así que lo que gasta esta barra se suma a lo suyo.

## Compilar

Con [rustup](https://rustup.rs), sin Visual Studio:

```powershell
rustup target add x86_64-pc-windows-gnullvm
rustup component add rust-mingw-x86_64-pc-windows-gnullvm
cargo build --release
```

El resultado queda en `target\x86_64-pc-windows-gnullvm\release\BetterTask.exe`. El instalador es ese mismo archivo con otro nombre: cópialo como `instalador\BetterTask-Instalador.exe`.

`cargo test` pasa las pruebas. `cargo build --release --features prueba --target-dir target\prueba` crea una versión para probar el aspecto: sale solo en el último monitor (o en el que diga `BETTERTASK_MONITOR`: un número o `todos`) y no toca la barra original.

## Código

`src\main.rs` arranca el programa y reparte el trabajo. El resto va por carpetas:

- `barra\`: las islas.
  - `app.rs`: ventanas, eventos, menús y bucle principal.
  - `gfx.rs`: qué se dibuja en la barra y en la tarjeta.
  - `anim.rs`, `places.rs`: animaciones y colocación; sitio de cada isla, imanes y huecos libres.
  - `winlist.rs`, `pins.rs`, `order.rs`: aplicaciones ancladas y ventanas abiertas; lo que se añade o se quita; el orden elegido arrastrando.
  - `screens.rs`: pantallas, sus nombres y en cuáles va la barra.
  - `tray.rs`, `media.rs`, `net.rs`, `perf.rs`: segundo plano, lo que suena, red, y CPU, GPU y memoria.
- `inicio\`: el menú de inicio (`start.rs`), su lista de aplicaciones (`catalog.rs`) y el apagado (`power.rs`).
- `paneles\`: lo que se abre desde las islas.
  - `card.rs`: tarjeta de vistas previas, historial y segundo plano.
  - `calendar.rs`: fechas y calendario.
  - `quick.rs`, `control.rs`, `notices.rs`: panel de ajustes rápidos; sonido, brillo y lo demás que enseña; notificaciones.
- `archivos\`: el explorador de archivos, con su propia ventana y su propio proceso.
- `ajustes\`: la ventana de configuración, también en su propio proceso: qué opciones hay (`rows.rs`) y cómo se ven (`window.rs`). Los cambios se mandan a la barra, que los aplica y los guarda.
- `sistema\`: el trato con Windows.
  - `taskbar.rs`: ocultar y mostrar la barra original, y espacio reservado.
  - `guard.rs`: el vigilante.
  - `startup.rs`, `instalador.rs`: iniciar con Windows; instalar y desinstalar.
  - `winkey.rs`, `wine.rs`: la tecla Windows y Win+E.
  - `front.rs`: traer una ventana delante.
  - `helper.rs`: ayudante de un instante que pregunta al shell de Windows, para que no deje su memoria en la barra.
- `comun\`: lo que comparten la barra y el explorador: el pintor, propio y por software (`paint.rs`; el texto lo forma DirectWrite), los iconos (`icons.rs`), las opciones y el tema (`settings.rs`), las paletas y los estilos (`theme.rs`) y utilidades (`util.rs`).

`build.rs` graba en el `.exe` la versión de `Cargo.toml` y el icono de `recursos\`.

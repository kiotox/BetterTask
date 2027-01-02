# Política de seguridad

## Versiones con soporte

Solo recibe correcciones la [última versión publicada](https://github.com/kiotox/BetterTask/releases/latest). Antes de avisar de un fallo, comprueba que sigue ocurriendo en ella.

## Cómo avisar de una vulnerabilidad

No abras una incidencia pública. Usa el aviso privado de GitHub: pestaña **Security** → **Report a vulnerability**, o [este enlace](https://github.com/kiotox/BetterTask/security/advisories/new).

Incluye:

- La versión de BetterTask y la de Windows (la que muestra `winver`).
- Los pasos para reproducirlo y qué puede conseguir quien lo aproveche.
- Los registros que ayuden (`BetterTask.log`, `BetterTask-archivos.log`), tras quitar nombres, rutas y cualquier dato personal.

Es un proyecto personal: no hay plazos garantizados ni recompensas. Deja tiempo para publicar la corrección antes de contar el fallo.

## Qué entra en esta política

Por ejemplo:

- Ejecutar programas o abrir direcciones sin que lo pidas.
- Conseguir más permisos de los que tiene tu usuario.
- Guardar o enviar pulsaciones, notificaciones, archivos u otros datos.
- Fallos del instalador o del desinstalador que borren o sustituyan archivos ajenos.
- Nombres de archivo, accesos directos o ajustes manipulados que provoquen lo anterior.

Los errores normales, sin efecto en la seguridad, van en las incidencias del repositorio.

## Cómo se comporta BetterTask

- Se instala solo para tu usuario, en `%LOCALAPPDATA%\Programs\BetterTask`, sin permisos de administrador.
- No tiene telemetría ni se actualiza solo.
- No usa ganchos de teclado ni inyecta código en otros programas. Para la tecla Windows recibe de Windows los avisos de pulsación (Raw Input), y no guarda lo que se escribe.
- Las notificaciones se leen al abrir su panel, con el permiso de Windows, y no se guardan.
- Con **Iniciar con Windows** crea un valor en `HKCU\...\CurrentVersion\Run` y una tarea programada para tu usuario.

## Descargas

Descarga el instalador solo desde las [versiones publicadas](https://github.com/kiotox/BetterTask/releases) de este repositorio. No está firmado, así que Windows puede avisar de que no lo reconoce. Puedes comprobarlo comparando su SHA-256 con el que muestra GitHub junto al archivo:

```powershell
Get-FileHash .\BetterTask-Instalador.exe -Algorithm SHA256
```

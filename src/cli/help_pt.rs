//! Cartão de ajuda e páginas por tópico. Mantenha cada linha com até
//! 80 colunas.

pub const HELP_TEXT: &str = r#"torust, busca de torrents nativa do terminal

uso
  torust                   abre a TUI de busca
  torust "magnet:?xt=..."  começa um download ao abrir (aspas no link)
  torust <file>.torrent    abre um arquivo .torrent ao abrir
  torust search <query>    mostra os resultados da busca em JSON
  torust seed <path>       compartilha arquivos que você já tem
  torust watch <dir>       baixa torrents colocados em <dir>
  torust serve             API HTTP para adicionar, na porta :9161
  torust files             serve downloads por HTTP na porta :9160
  torust get <url>         baixa um arquivo por HTTP(S), com retomada
  torust browser install   deixa a extensão do navegador passar downloads
                           para o torust
  torust mcp               deixa agentes de IA (Claude, Cursor, Codex)
                           usarem o torust
  torust attach            TUI em sessão tmux persistente (ctrl-b d solta)
  torust update            atualiza para a versão mais recente e reinicia
                           qualquer daemon
  torust --version         mostra a versão

na TUI
  teclas                   digite para buscar em todas as fontes de uma vez,
                           enter para executar, setas para mover, d para
                           baixar, ? para o resto
  já aberto                um magnet ou .torrent passado ao torust entra
                           naquela janela

flags
  --category <name>        busca: games, movies, tv ou anime
  --timeout <dur>          busca: limite para a busca toda (padrão 45s)
  --to <dir>               watch, serve: para onde os arquivos vão
  --seed-time <dur>        seed, watch, serve: para de semear um torrent
                           esse tempo depois que ele termina (1h, 30m,
                           90s, 2d)
  --delete-files           com --seed-time: apaga os arquivos também
  --daemon                 seed, watch, serve, files: roda em segundo plano
  --port <n>               serve, files: padrão 9161, 9160
  --host <addr>            serve, files: padrão 127.0.0.1
  --token <secret>         serve, files: necessário para um --host público
  --dir <dir>              files: pasta para servir
  --no-playlist            TUI, watch, serve: sem playlist.m3u nos
                           downloads concluídos (ou TORUST_NO_PLAYLIST=1)
  --interface <name|ip>    prende toda conexão a uma interface (uma VPN)
  --peer-port <n>          porta fixa de escuta, a que deve ser redirecionada
  --dht-port <n>           porta fixa do DHT
  --force                  update: mesmo já estando na versão atual

mais
  torust help <command>    search, seed, watch, serve, files ou mcp em
                           detalhe
  torust help network      uma VPN, portas, limites de velocidade, proporção
                           de semeadura
  torust help config       seus próprios indexadores, cantos quadrados
  torust help get          downloads diretos (help browser: a extensão)
"#;

const SEED_LIMIT: &str = r#"  --seed-time <dur>        para de semear um torrent esse tempo depois que
                           ele termina (1h, 30m, 90s, 2d); os arquivos
                           ficam
  --delete-files           com --seed-time, apaga também os dados baixados"#;
const DAEMON: &str = r#"  --daemon                 roda em segundo plano, para você poder sair da
                           sessão e ele continuar rodando; mostra o pid e
                           o caminho do log"#;
const NO_PLAYLIST: &str = r#"  --no-playlist            pula a playlist.m3u (ou defina
                           TORUST_NO_PLAYLIST=1)"#;
const NETWORK_FLAGS: &str = r#"  flags de rede            --interface, --peer-port, --dht-port: torust help
                           network"#;
const PLAYLISTS: &str = r#"playlists
  playlist.m3u             gravada em cada pasta de um download concluído
                           com 2 ou mais arquivos de áudio ou vídeo, na
                           ordem natural dos nomes de arquivo
  playlists existentes     mantidas"#;

pub const HELP_TOPICS: [&str; 10] = [
    "search", "seed", "watch", "serve", "files", "network", "config", "get", "browser", "mcp",
];

/// O nome canônico do tópico, quando ele é um tópico.
pub fn is_help_topic(name: &str) -> Option<&'static str> {
    HELP_TOPICS.iter().copied().find(|t| *t == name)
}

fn topic_page(topic: &str) -> String {
    match topic {
        "search" => r#"torust search <query>

flags
  --category <name>        games, movies, tv ou anime
  --timeout <dur>          limite para a busca toda (padrão 45s; 20s, 2m)
  --interface <name|ip>    prende a busca a uma interface: torust help
                           network

saída
  stdout                   um documento JSON, com um relatório por fonte em
                           "sources"
  passado o --timeout      uma fonte é relatada com o código "timeout" e as
                           outras ainda são mostradas
  saída 1                  só quando nenhuma fonte respondeu
"#
        .to_string(),
        "seed" => format!(
            r#"torust seed <path>

  torust seed ./album      transforma a pasta em um torrent, salva
                           album.torrent ao lado dela, mostra o magnet e
                           começa a compartilhar

flags
{SEED_LIMIT}
{DAEMON}
{NETWORK_FLAGS}
"#,
            SEED_LIMIT = SEED_LIMIT,
            DAEMON = DAEMON,
            NETWORK_FLAGS = NETWORK_FLAGS
        ),
        "watch" => format!(
            r#"torust watch <dir>

  coloque em <dir>         um .torrent, ou um .magnet/.txt com um magnet,
                           um info hash ou um link para um .torrent
  cada um                  baixa e depois semeia
  arquivos tratados        vão para <dir>/.processed (ou /.failed)

flags
  --to <dir>               para onde os arquivos vão
{SEED_LIMIT}
{DAEMON}
{NO_PLAYLIST}
{NETWORK_FLAGS}

{PLAYLISTS}
"#,
            SEED_LIMIT = SEED_LIMIT,
            DAEMON = DAEMON,
            NO_PLAYLIST = NO_PLAYLIST,
            NETWORK_FLAGS = NETWORK_FLAGS,
            PLAYLISTS = PLAYLISTS
        ),
        "serve" => format!(
            r#"torust serve

api
  POST /add                {{"magnet":"..."}}     um magnet ou info hash
                           {{"torrent":"<b64>"}}  base64 ou um URI data:
                           {{"link":"..."}}       o "link" que uma linha da
                                                busca mostrou
                           "seedTime":"30d"     opcional, o limite de
                                                semeadura daquele torrent
                                                (0 = nunca parar)
  POST /control            {{"id":"...","action":"pause"}}
                           ações: pause, resume, start-seed, stop-seed,
                           remove, delete, seed-time, recheck
                           seed-time aceita "seedTime":"30d" ("" = herdar)
  GET  /downloads          downloads e semeaduras ativos
  GET  /health             sinal de vida (sem autenticação)
  GET  /network            endereço, online, porta de escuta, pares de
                           entrada
  POST /network            {{"interface":..,"peerPort":..,"dhtPort":..}}
                           muda os valores no lugar, sem reiniciar; null
                           limpa um campo

flags
  --port <n>               padrão 9161
  --host <addr>            padrão 127.0.0.1
  --token <secret>         necessário para um --host público (ou
                           TORUST_API_TOKEN)
  --to <dir>               para onde os arquivos vão
{SEED_LIMIT}
  por torrent              um "seedTime" definido pela api vence o
                           --seed-time
{DAEMON}
{NO_PLAYLIST}
{NETWORK_FLAGS}

{PLAYLISTS}
"#,
            SEED_LIMIT = SEED_LIMIT,
            DAEMON = DAEMON,
            NO_PLAYLIST = NO_PLAYLIST,
            NETWORK_FLAGS = NETWORK_FLAGS,
            PLAYLISTS = PLAYLISTS
        ),
        "files" => format!(
            r#"torust files

api (somente leitura)
  GET /                    lista a pasta (JSON)
  GET /<path>              transmite um arquivo (aceita Range para buscar
                           um ponto e retomar)

flags
  --port <n>               padrão 9160
  --host <addr>            padrão 127.0.0.1
  --token <secret>         necessário para um --host público (ou
                           TORUST_FILES_TOKEN)
  --dir <dir>              pasta para servir (padrão: sua pasta de
                           downloads)
{DAEMON}
"#,
            DAEMON = DAEMON
        ),
        "get" => r#"torust get <url>

  torust get https://host/file.iso
                           baixa para a sua pasta de downloads com até 16
                           conexões, com uma barra de progresso de uma
                           linha
  ctrl-c                   para e mantém o progresso: o mesmo comando de
                           novo continua de onde parou
  o nome                   --out, senão o Content-Disposition do servidor,
                           senão a URL; um arquivo existente nunca é
                           substituído, o novo vira "name (1).ext"
  um arquivo alterado      (novo ETag ou Last-Modified) recomeça limpo

flags
  --dir <dir>              para onde o arquivo vai (padrão: pasta de
                           downloads)
  --connections <n>        1-32 (padrão 16); servidores sem intervalos de
                           bytes sempre recebem uma
  --out <name>             nome do arquivo
  --sha256 <hex>           confere o arquivo concluído (ou um fragmento
                           de URL #sha256=<hex>)
  --limit <rate>           limita a velocidade: 800k, 5MB (por segundo)
  --interface <name|ip>    prende a uma interface: torust help network
  --bond <auto|if,if>      espalha as conexões por vários links de uma vez
                           (Wi-Fi + Ethernet ou um celular compartilhando
                           a conexão): auto escolhe todos os conectados,
                           ou nomeie os links (en0,en7)

config.json
  "httpConnections": 16    conexões padrão para o app e o torust get
  "httpBond": true         sempre combinar links (ou "en0,en7"; padrão
                           desligado)
  "httpSpeedLimit": "5MB"  limite global para downloads diretos (padrão
                           desligado)
"#
        .to_string(),
        "browser" => r#"torust browser install|uninstall|status

  install                  grava o manifesto de mensagens nativas
                           dev.mhdibrahimcn.torust para cada navegador,
                           para a extensão do torust poder passar
                           downloads para ele
  uninstall                remove os manifestos
  status                   o que está instalado e o id da extensão

flags (install, uninstall; nenhuma = todos)
  --chrome --chromium --edge --brave --firefox

como funciona
  a extensão               captura um download e envia o link, o nome do
                           arquivo, o referrer e os cookies daquele site
                           para `torust native-host`, que o coloca na
                           caixa de entrada do torust
  o app                    pega o download; quando não está rodando, o
                           torust-gui é iniciado se estiver instalado,
                           senão o link espera lá
  cookies                  vão só para aquele site e redirecionamentos
                           dentro dele
  Windows                  install mostra as linhas reg add para executar
  TORUST_EXTENSION_ID      substitui o id da extensão do Chrome (uma
                           versão de desenvolvimento)
"#
        .to_string(),
        "mcp" => r#"torust mcp

  um servidor MCP em stdio para agentes de IA: Claude Desktop, Claude Code,
  Cursor, Codex, qualquer cliente MCP. Eles buscam, adicionam, acompanham e
  controlam downloads.

configuração
  Claude Code              claude mcp add torust -- torust mcp
  Codex                    codex mcp add torust -- torust mcp
  Claude Desktop, Cursor   {"mcpServers": {"torust": {"command": "torust",
                           "args": ["mcp"]}}}
  só o app (sem CLI)       o mesmo com o exe do próprio app: torust-gui mcp
                           (a página de Integração do app mostra o caminho
                           completo)

ferramentas
  search_torrents          query, source?, limit?
  add_download             link (magnet, info hash, .torrent ou URL
                           http(s)), folder?
  list_downloads           status?: all, active, queued, paused, failed,
                           seeding, finished
  download_details         id: progresso por arquivo, trackers, os limites
                           dele
  pause, resume            id
  remove                   id, delete_files? (padrão false: os arquivos
                           ficam)
  set_speed_limit          id? (nenhum = global), down?, up? ("2MB",
                           "off")

como funciona
  busca                    roda no torust mcp, nas fontes do próprio torust
  o resto                  vai para o app em execução por uma API local
                           (127.0.0.1, uma porta e um token aleatórios em
                           agent-api.json), então os downloads continuam
                           depois que a sessão do agente termina
  app sem rodar            um daemon torust serve é usado no lugar
                           (TORUST_API_PORT, TORUST_API_TOKEN), senão o app
                           é iniciado se estiver instalado
  interruptores            a página de Integração do app: um para cada tipo
                           de pedido, todos ligados por padrão, e Permitir
                           agentes de IA para desligar a API local
"#
        .to_string(),
        "network" => r#"rede, prendendo a uma VPN ou interface

flags (TUI, seed, watch, serve; search aceita só --interface)
  --interface <name|ip>    prende todo socket de par, tracker, DHT e busca
                           a uma interface (wg0, tun0, NordLynx, utun4) ou
                           ao endereço IPv4 dela
  --peer-port <n>          porta fixa de escuta TCP/uTP, a que deve ser
                           redirecionada para pares de entrada (aleatória
                           nos outros casos)
  --dht-port <n>           porta UDP fixa do DHT (precisa ser diferente de
                           --peer-port)
  ambiente                 TORUST_INTERFACE, TORUST_PEER_PORT,
                           TORUST_DHT_PORT; as flags vencem

velocidade e semeadura (TUI, seed, watch, serve)
  --down-limit <rate>      limite de download de torrent (800k, 5MB; 0 =
                           sem limite), ou TORUST_DOWNLOAD_LIMIT
  --up-limit <rate>        limite de upload de torrent, ou
                           TORUST_UPLOAD_LIMIT
  --seed-ratio <n>         para de semear nesta proporção de upload sobre
                           tamanho (1, 2.5)
  --no-upnp                sem redirecionamento de porta UPnP no roteador

preso a uma interface
  se ela cai               downloads e semeaduras pausam em vez de pegar
                           outra rota, e retomam sozinhos quando ela
                           volta, no endereço novo dela se ele tiver mudado
  fica desligado           UPnP, NAT-PMP e pares WebRTC: quem é dono do
                           gateway da interface é dono do mapa de portas
  não preso                consultas DNS (o resolvedor do sistema) e os
                           processos git/npm que o torust update inicia
  IPv6                     não, só IPv4
  Linux, macOS             define o endereço de origem, então use uma VPN
                           que roteie todo o tráfego (um túnel completo, o
                           padrão comum)
  Windows                  também fixa a interface de saída
  indexadores locais       um seu em 127.0.0.1 ou localhost é alcançado
                           direto enquanto a interface está de pé; nada
                           enviado para lá sai desta máquina
  torust update            um daemon que ele reinicia mantém as flags dele,
                           não o ambiente
  torust serve             GET /network lê o estado, POST /network muda o
                           estado no lugar: torust help serve
"#
        .to_string(),
        "config" => format!(
            r#"config, o arquivo de configuração do torust

  {config_file}
  edições                  valem na próxima abertura
  "language": "pt-BR"      idioma da interface; "en" é inglês e sem a
                           chave segue o sistema
  "corners": "square"      cantos quadrados nas caixas da TUI, no lugar
                           dos arredondados
  "indexers": [...]        seus próprios feeds de busca: onde a TUI, o app
                           de computador, o app de celular e o torust
                           search procuram
  "builtinIndexers": true  também busca na lista embutida que versões
                           anteriores buscavam por padrão (desligado se
                           não for definido); TORUST_BUILTIN_INDEXERS=1
                           ou 0 vence esse valor
  "downloadLimit": "5MB"   limite de download de torrent ("uploadLimit"
                           para upload); TORUST_DOWNLOAD_LIMIT /
                           TORUST_UPLOAD_LIMIT e --down-limit /
                           --up-limit vencem esse valor
  "altDownloadLimit"       limites alternativos ("altUploadLimit"),
                           ligados com "altSpeed": true ou por
                           "altSchedule": {{"enabled": true, "days": 31,
                           "fromMin": 1320, "toMin": 420}} (days:
                           segunda = 1, terça = 2, ... domingo = 64)
  "seedRatio": 2           para de semear nesta proporção de upload sobre
                           tamanho
  "peerPort": 51413        porta fixa de escuta (ausente = uma aleatória
                           salva)
  "upnp": false            sem redirecionamento de porta UPnP

indexadores
  {{"indexers": [{{"name": "mine", "url": "https://host/search?q={{query}}",
                 "categories": ["movies", "tv"]}}]}}
  name                     a etiqueta que os resultados dele carregam
  url                      qualquer endereço que responda a uma busca com
                           um feed RSS ou Atom; {{query}} vira o que você
                           buscou, e o resto (uma chave, um filtro de
                           categoria) é enviado como foi escrito
  categories               as abas que ele alimenta (games, movies, tv,
                           anime); sem nenhuma, aparece só em Todas
  uma linha precisa        de um link magnet, do arquivo .torrent dela (um
                           enclosure, ou um link terminando em .torrent)
                           ou de um info hash
  também lidos             seeders, leechers e tamanho, quando o feed os
                           traz
  arquivos .torrent        buscados só quando você adiciona a linha
  torrents privados        ficam nos próprios trackers, sem DHT, troca de
                           pares ou descoberta local; a recusa de um
                           tracker aparece na linha
  listas de clientes       o torust se anuncia como rqbit (librqbit), e um
                           tracker que só aceita clientes listados vai
                           recusá-lo
  chaves                   a url de um indexador, o "link" de uma linha e
                           um magnet privado podem guardar as suas; o
                           torust search as mostra, então guarde a saída
                           dele só para você
  logins                   o torust nunca faz login: um site que precisa
                           de um fica atrás de algo seu que guarda o
                           login e responde em uma URL, nesta máquina ou
                           em outra
  torust search            relata as linhas de cada indexador como "read"
                           e "skipped", mostra por que uma entrada ficou
                           de fora, e dá a uma linha adicionada pelo
                           arquivo .torrent dela um "link" onde o magnet
                           ficaria
"#,
            config_file = crate::config::config_file().display()
        ),
        _ => HELP_TEXT.to_string(),
    }
}

pub fn help_text(topic: Option<&str>) -> String {
    match topic {
        Some(t) => topic_page(t),
        None => HELP_TEXT.to_string(),
    }
}

# Plugin Bling para o OxidStore

Leva os pedidos pagos da loja ao [Bling](https://www.bling.com.br) (API v3) e traz a nota fiscal de volta.

> **Nunca foi testado contra o Bling de verdade.** Foi escrito a partir da documentação pública e testado
> apenas contra o Bling falso de `test/fake_bling.py`. Antes de usar com vendas reais, faça um pedido de
> teste e confira no Bling o contato, os produtos, o pedido de venda e a nota.

## O que ele faz

Quando um pedido é pago:

1. acha o contato pelo CPF/CNPJ, ou cria;
2. acha cada produto pelo SKU, ou cria com NCM e GTIN;
3. cria o pedido de venda (número da loja = número do pedido) e grava o id do Bling no pedido (`bling-123`);
4. **só se você ligar** "Request the NF-e": gera a NF-e, envia à Sefaz e grava número, série, chave, DANFE e XML no pedido.

Com a opção desligada (o padrão), a nota que você emitir no Bling volta pelo webhook.

Quando a loja cancela um pedido (cliente, Admin, MCP ou pagamento que venceu), o plugin põe o pedido de venda como **Cancelado** no Bling. **A nota fiscal é com você:** o plugin não cancela nem devolve NF-e. Se o pedido já tem nota, o aviso aparece junto do evento na página do plugin no Admin. Um pedido cancelado antes de chegar ao Bling não é criado.

## Requisitos

- OxidStore com suporte a nota fiscal (`invoice_data` e `record_invoice`), a primeira versão depois da `0.0.16-beta`.
- Em **Configurações → Checkout**, ligue **Pedir CPF/CNPJ em todo checkout**. Sem documento não há NF-e.
- No Bling: dados fiscais da empresa, certificado digital, natureza de operação e série da NF-e configurados, e uma forma de pagamento ativa para cada meio que a loja usa.

## Instalação

1. No Bling, em **Central de Extensões → Área do Integrador**, crie um aplicativo:
   - **Link de redirecionamento:** `https://SUA-LOJA/api/v1/webhooks/plugins/bling`
   - **Escopos:** contatos, produtos, pedidos de venda, notas fiscais (NF-e), formas de pagamento e situações. Mudar os escopos depois exige autorizar de novo.
2. Copie o **Client Id** e o **Client Secret** (aba "Informações do app").
3. `./build.sh` e envie `dist/bling.oxid` em `/admin/plugins`. Confira as permissões: o plugin recebe nome, CPF/CNPJ e endereço dos clientes.
4. No plugin, cole o Client Id e o Client Secret, invente um **código de autorização** com 16 caracteres ou mais e ative.
5. No navegador, logado no Bling, abra (os 30 segundos de validade do código são tratados pelo plugin):

   ```
   https://bling.com.br/Api/v3/oauth/authorize?response_type=code&client_id=SEU_CLIENT_ID&state=SEU_CODIGO
   ```

   A loja deve responder "Bling connected".
6. Para receber do Bling o que muda nas notas, na aba **Webhooks** do aplicativo use a mesma URL do passo 1 e marque o recurso **Nota fiscal**.

## Comportamento e limites

- O Bling aceita 3 requisições por segundo: o plugin espera entre elas e faz no máximo 9 por execução. O que sobra continua a cada 5 minutos.
- Uma falha é repetida a cada 5 minutos; depois de 200 falhas o pedido é abandonado (aparece no log do servidor).
- O refresh token do Bling vale 30 dias; o plugin o renova uma vez por dia. Se a loja ficar fora do ar por mais tempo, autorize de novo.
- Os dados do cliente ficam no armazenamento do plugin, cifrados, só até o pedido de venda ser criado. Se o pedido for abandonado por falhas, são apagados junto.
- Pedido com item digital: vai para o Bling, mas a nota não é pedida sozinha.
- **Ainda não faz:** cancelar ou devolver a NF-e, baixar estoque, NFS-e e NFC-e.
- Não confirmado com o Bling real: nomes dos escopos, o campo `numeroPedidoLoja` em notas emitidas à mão, o formato exato das respostas de `gerar-nfe`, os nomes "Vendas" e "Cancelado" das situações (há o campo de id na configuração) e se o pedido de venda precisa de mais campos fiscais.

## Desenvolvimento

```sh
./build.sh   # testes unitários e dist/bling.oxid, só com Docker
```

Teste ponta a ponta, com um checkout do oxid-store e o harness em `HARNESS_ENV=development`:

```sh
OXIDSTORE=../oxid-store
HARNESS_ENV=development $OXIDSTORE/scripts/harness/up.sh
$OXIDSTORE/scripts/harness/seed.sh
OXIDSTORE=$OXIDSTORE bash test/e2e.sh
$OXIDSTORE/scripts/harness/down.sh
```

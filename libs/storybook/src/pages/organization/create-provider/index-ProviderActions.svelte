<script lang="ts">
  import { PermissionRequest } from '../../../components/permission'
  import DotsThreeIcon from 'phosphor-svelte/lib/DotsThreeIcon'
  import { Popup } from '../../../components/popup'

  import { untrack } from 'svelte'

  import { getCreateProviderController } from '../../../context'
  import { AlertDialog } from '../../../components/dialog'
  import { Button } from '../../../components/buttons'

  const controller = untrack(() => getCreateProviderController())
  let integrationId = $derived(controller.store.getState().savedProvider?.id)
  let confirm = $state(false)
  let deleting = $state(false)
</script>

<Popup.Root>
  <Popup.Trigger aria-label="Provider actions">
    <DotsThreeIcon aria-hidden="true" class="size-4"></DotsThreeIcon>
  </Popup.Trigger><Popup.Content aria-label="Provider actions">
    {#if controller.onDeleteProvider && integrationId}<PermissionRequest
        actions={['provider.delete']}
        resource={{ type: 'Provider', id: integrationId }}
      >
        {#snippet children(allowed)}<Popup.Item disabled={!allowed || deleting} onSelect={() => (confirm = true)}>
            Delete integration
          </Popup.Item>{/snippet}
      </PermissionRequest>{:else}<PermissionRequest actions={['provider.create']}>
        {#snippet children(allowed)}{#if allowed}<Popup.Item onSelect={controller.onCloneProvider}>
              Clone provider
            </Popup.Item>{:else}{/if}{/snippet}
      </PermissionRequest>{/if}
  </Popup.Content>
</Popup.Root>

<AlertDialog.Root
  open={confirm}
  onOpenChange={(open) => {
    if (!deleting) confirm = open
  }}
>
  <AlertDialog.Content>
    <AlertDialog.Header><AlertDialog.Title>Delete integration?</AlertDialog.Title></AlertDialog.Header>
    <AlertDialog.Body>
      <AlertDialog.Description>This removes the integration and its installed models.</AlertDialog.Description>
    </AlertDialog.Body>
    <AlertDialog.Footer>
      <Button type="button" disabled={deleting} onclick={() => (confirm = false)}>Cancel</Button>
      <Button
        type="button"
        variant="destructive"
        disabled={deleting}
        onclick={async () => {
          if (deleting) return
          deleting = true
          try {
            if (await controller.onDeleteProvider?.()) confirm = false
          } finally {
            deleting = false
          }
        }}
      >
        Delete integration
      </Button>
    </AlertDialog.Footer>
  </AlertDialog.Content>
</AlertDialog.Root>

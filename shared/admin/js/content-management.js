/* Shared by both sites. Update through Heron's sync-admin script. */
function contentWorkspace(personal = false) {
  let journeyTimeline = null;
  return {
    personal, signedIn: false, drafts: [], types: [], error: '', loading: true, busy: false,
    storyReview: null, reviewBusy: false, reviewError: '', locationMatches: [], addressMatches: [], selectedAddress: null,
    publicLabel: '', publicLatitude: '', publicLongitude: '',
    chartReady: false, chartError: '', phasePreview: null, filtersOpen: false, view: 'list', page: 1, pageSize: 20, selected: [],
    filters: {search: '', tag: '', docType: '', status: '', author: '', dateFrom: '', dateTo: '', sort: personal ? 'drafts' : 'recent'},
    get stateKey() { return this.personal ? 'my-content-state' : 'admin-content-state'; },
    async init() {
      try {
        if (!await requireContentLogin()) return;
        this.signedIn = true;
        const saved = JSON.parse(sessionStorage.getItem(this.stateKey) || 'null');
        if (saved) { Object.assign(this.filters, saved.filters); this.page = saved.page || 1; this.view = saved.view || 'list'; }
        const schema = await Alpine.store('api').call('content_schema');
        this.types = Object.entries(schema.types).map(([value, type]) => ({value, label: type.label}));
        await this.load();
        this.$watch('filters', () => { this.page = 1; this.persist(); });
        this.$watch('page', () => this.persist());
        this.$watch('view', () => this.persist());
      } catch (error) { this.error = error.message; }
      finally { this.loading = false; }
    },
    persist() { sessionStorage.setItem(this.stateKey, JSON.stringify({filters: this.filters, page: this.page, view: this.view})); },
    async load() {
      this.error = '';
      try {
        const response = await Alpine.store('api').call('content_list', {mine: this.personal});
        this.drafts = response.drafts || [];
        this.selected = [];
        this.page = Math.min(this.page, this.pages);
        if (this.personal && this.$nextTick) {
          await this.$nextTick();
          this.renderJourneyTimeline();
        }
      } catch (error) { this.error = error.message; }
    },
    get tags() { return [...new Set(this.drafts.flatMap(d => d.tag_names || []))].sort(); },
    get filtered() {
      const f = this.filters, search = f.search.toLowerCase(), author = f.author.toLowerCase();
      const matchesSearch = d => search.startsWith('#')
        ? (d.tag_names || []).includes(search.slice(1))
        : `${d.title} ${d.description || ''} ${(d.tag_names || []).join(' ')}`.toLowerCase().includes(search);
      const rows = this.drafts.filter(d => (!f.docType || d.doc_type === f.docType)
        && (!f.status || d.status === f.status)
        && (!author || (d.author || '').toLowerCase().includes(author))
        && (!f.tag || (d.tag_names || []).includes(f.tag))
        && (!search || matchesSearch(d))
        && (!f.dateFrom || (d.submitted_at || '').slice(0, 10) >= f.dateFrom)
        && (!f.dateTo || (!!d.submitted_at && d.submitted_at.slice(0, 10) <= f.dateTo)));
      return rows.sort((a, b) => {
        if (f.sort === 'recent') return b.id - a.id;
        if (f.sort === 'drafts') return Number(b.status === 'draft') - Number(a.status === 'draft') || b.id - a.id;
        return String(a[f.sort] || '').localeCompare(String(b[f.sort] || ''));
      });
    },
    // Personal notebook dates describe recorded activity, never expected completion.
    get experiments() {
      if (!this.personal) return [];
      return this.drafts.filter(d => d.doc_type === 'experiment').map(draft => {
        let work = {};
        try { work = JSON.parse(draft.details || '{}') || {}; } catch {}
        const moments = [
          ['interest', 'An interest took shape', work.interest_at],
          ['exploring', 'Started exploring', work.exploring_at || work.start_date],
          ['action', 'Opened space for action', work.action_at],
          ['story', 'Began telling a story', work.story_at],
        ].filter(([, , date]) => typeof date === 'string' && /^\d{4}-\d{2}-\d{2}(T.*)?$/.test(date) && Number.isFinite(Date.parse(date)))
          .map(([key, label, date]) => ({key, label, date, display: new Date(date.length === 10 ? date + 'T12:00:00' : date).toLocaleDateString(undefined, {month:'short', day:'numeric', year:'numeric'})}))
          .sort((a, b) => a.date.localeCompare(b.date));
        return {id: draft.id, work, draft, title: draft.title || 'An experiment taking shape', moments,
          latest: moments.at(-1)?.date || ''};
      }).sort((a, b) => b.latest.localeCompare(a.latest) || b.id - a.id);
    },
    get journeyChart() {
      const rows = this.experiments;
      const now = new Date();
      return {rows: rows.map(row => {
        const w = row.work, meta = row.draft.meta || {};
        const notes = {
          interest: [['Interest', w.interest], ['Why it matters', w.why], ['Brain dump', w.brain_dump], ['Chosen experiment', w.chosen_piece], ['Hope', w.hope], ['Needs', w.needs], ['Setup notes', w.setup_notes]],
          exploring: [['Interest', w.interest], ['Why it matters', w.why], ['Brain dump', w.brain_dump], ['Chosen experiment', w.chosen_piece], ['Hope', w.hope], ['Needs', w.needs], ['Setup notes', w.setup_notes], ['Exploration notes', w.week_one_notes], ['Discoveries', w.discovered], ['Check-in notes', w.checkin_notes]],
          action: [['Next action', w.action], ['Action notes', w.week_two_notes]],
          story: [['What I explored', meta.story_exploration], ['What happened', meta.story_happened], ['What I’m taking away', meta.story_takeaway]],
        };
        const submitted = ['submitted', 'approved', 'deployed'].includes(row.draft.status);
        const blocks = row.moments.map((moment, index) => {
          const next = row.moments[index + 1];
          const end = next?.date || (submitted ? row.draft.submitted_at : null);
          const open = !next && !submitted;
          const start = new Date(moment.date.length === 10 ? moment.date + 'T12:00:00' : moment.date);
          const finish = end && Number.isFinite(Date.parse(end)) ? new Date(end.length === 10 ? end + 'T12:00:00' : end) : open ? now : null;
          const label = {interest:'Interest', exploring:'Exploration', action:'Action', story:'Story'}[moment.key];
          return {key: moment.key, title: row.title, label, open, start, end: finish && finish >= start ? finish : null,
            state: next || submitted ? 'Phase recorded' : 'Open phase',
            dates: moment.display + (end ? ' – ' + new Date(end.length === 10 ? end + 'T12:00:00' : end).toLocaleDateString() : open ? ' · Open phase' : ' · End date not recorded'),
            notes: notes[moment.key].filter(([, text]) => typeof text === 'string' && text.trim()).map(([label, text]) => ({label, text}))};
        });
        return {...row, blocks};
      })};
    },
    renderJourneyTimeline() {
      const host = this.$refs?.journeyChart;
      if (!this.personal || !host) return;
      try {
        if (!window.createExperimentTimeline) throw new Error('Timeline unavailable. You can still open your experiments below.');
        const rows = this.journeyChart.rows;
        this.phasePreview = null;
        if (journeyTimeline) journeyTimeline.update(rows);
        else journeyTimeline = window.createExperimentTimeline(host, rows,
          block => { this.phasePreview = block; }, id => this.editorUrl('experiment', id));
        this.chartReady = true; this.chartError = '';
      } catch (error) {
        this.chartReady = false; this.chartError = error.message || 'Timeline unavailable. Open your experiments below.';
      }
    },
    chartControl(action) { journeyTimeline?.[action]?.(); },
    destroy() { journeyTimeline?.destroy(); journeyTimeline = null; },
    get pages() { return Math.max(1, Math.ceil(this.filtered.length / this.pageSize)); },
    get visible() { return this.filtered.slice((this.page - 1) * this.pageSize, this.page * this.pageSize); },
    editorUrl(type, id) {
      if (type === 'experiment') return '/my/experiment/' + (id ? `?id=${encodeURIComponent(id)}` : '');
      const base = this.personal ? '/my/content/edit/' : (window.contentEditorRoutes?.[type] || '/admin/content/edit/');
      const params = new URLSearchParams({doc_type: type});
      if (id) params.set('id', id);
      return `${base}?${params}`;
    },
    openStoryReview(draft) {
      this.storyReview = draft;
      this.reviewError = '';
      this.locationMatches = [];
      this.addressMatches = [];
      this.selectedAddress = null;
      this.publicLabel = '';
      this.publicLatitude = '';
      this.publicLongitude = '';
      this.$refs.storyReviewDialog.showModal();
    },
    get storyLocationRequest() { return this.storyReview?.meta?.private_story_location; },
    get requestedLocationLabel() {
      const request = this.storyLocationRequest;
      if (!request) return '';
      const street = request.kind === 'intersection' ? request.street + ' & ' + request.crossStreet : request.address;
      return [street, request.city, request.state].join(', ');
    },
    get publicAreaLabel() {
      const request = this.storyLocationRequest;
      return request ? [request.city, request.state].filter(Boolean).join(', ') : '';
    },
    get validReviewPoint() {
      const latitude = Number(this.publicLatitude), longitude = Number(this.publicLongitude);
      return (this.storyLocationRequest?.precision === 'area' || this.publicLabel.trim()) && this.publicLatitude !== '' && this.publicLatitude != null &&
        this.publicLongitude !== '' && this.publicLongitude != null &&
        Number.isFinite(latitude) && Math.abs(latitude) <= 90 &&
        Number.isFinite(longitude) && Math.abs(longitude) <= 180;
    },
    get publicMapUrl() {
      if (!this.validReviewPoint) return '';
      const lat = Number(this.publicLatitude), lon = Number(this.publicLongitude);
      return `https://www.openstreetmap.org/?mlat=${lat}&mlon=${lon}#map=17/${lat}/${lon}`;
    },
    chooseReviewLocation(point) {
      this.publicLabel = point.label;
      this.publicLatitude = point.latitude;
      this.publicLongitude = point.longitude;
      this.locationMatches = [];
    },
    async resolveReviewLocation(addressPoint) {
      if (this.reviewBusy || !this.storyLocationRequest) return;
      this.reviewBusy = true;
      this.reviewError = '';
      this.locationMatches = [];
      this.addressMatches = [];
      this.selectedAddress = addressPoint ?? null;
      if (addressPoint && this.storyLocationRequest.precision !== 'nearby') {
        this.chooseReviewLocation(addressPoint);
        this.reviewBusy = false;
        return;
      }
      this.publicLabel = '';
      this.publicLatitude = '';
      this.publicLongitude = '';
      try {
        const resolver = await import('/assets/js/story-review-location.mjs');
        try {
          this.locationMatches = addressPoint
            ? await resolver.resolveNearbyStoryCrossings(addressPoint)
            : await resolver.resolveStoryReviewLocation(this.storyLocationRequest);
        } catch (error) {
          if (error instanceof resolver.CountyAddressSelection) this.addressMatches = error.matches;
          throw error;
        }
        if (this.locationMatches.length === 1) this.chooseReviewLocation(this.locationMatches[0]);
      } catch (error) { this.reviewError = error.message; }
      finally { this.reviewBusy = false; }
    },
    async approveStoryLocation() {
      if (this.reviewBusy || !this.storyReview || !this.validReviewPoint) return;
      this.reviewBusy = true;
      this.reviewError = '';
      try {
        await Alpine.store('api').call('content_approve', {id: this.storyReview.id}, {story_location: {
          label: this.storyLocationRequest.precision === 'area' ? this.publicAreaLabel : this.publicLabel.trim(), latitude: Number(this.publicLatitude), longitude: Number(this.publicLongitude)
        }});
        this.$refs.storyReviewDialog.close();
        await this.load();
      } catch (error) { this.reviewError = error.message; }
      finally { this.reviewBusy = false; }
    },
    async approve(draft) {
      if (draft.meta?.private_story_location) { this.openStoryReview(draft); return; }
      if (this.busy || !confirm(`Approve “${draft.title}” for the next site build?`)) return;
      this.busy = true;
      try { await Alpine.store('api').call('content_approve', {id: draft.id}, {}); await this.load(); }
      catch (error) { this.error = error.message; }
      finally { this.busy = false; }
    },
    async bulk(action) {
      if (this.busy || !this.selected.length || !confirm(`${action === 'approve' ? 'Approve' : 'Delete'} ${this.selected.length} selected items?`)) return;
      this.busy = true;
      try {
        await Alpine.store('api').call(action === 'approve' ? 'draft_bulk_approve' : 'delete_draft_api', {}, {ids: this.selected.map(Number)});
        await this.load();
      } catch (error) { this.error = error.message; }
      finally { this.busy = false; }
    }
  };
}

function siteRoles() {
  return {
    users: [], roles: [], assignments: [], search: '', lookupEmail: '', userId: '', roleId: '', error: '', message: '', busy: false,
    async init() { await this.load(); },
    async load() {
      this.error = '';
      try {
        [this.users, this.roles, this.assignments] = await Promise.all([
          Alpine.store('api').call('site_users'), Alpine.store('api').call('roles_list'), Alpine.store('api').call('get_memberships')
        ]);
        this.roles = this.roles.filter(r => ['admin', 'reviewer', 'member', 'organizer', 'volunteer', 'guest'].includes(r.name));
      } catch (error) { this.error = error.message; }
    },
    get filteredUsers() { const q = this.search.toLowerCase(); return this.users.filter(u => `${u.username} ${u.email}`.toLowerCase().includes(q)); },
    userRoles(id) { return this.assignments.filter(m => m.user_id === id); },
    roleName(id) { return this.roles.find(r => r.id === id)?.name || 'Unknown role'; },
    async lookup() {
      this.error = ''; this.message = '';
      if (!this.lookupEmail.trim()) return;
      try {
        const matches = await Alpine.store('api').call('site_users', {email: this.lookupEmail.trim()});
        if (!matches.length) { this.message = 'No active account matches that email.'; return; }
        const user = matches[0];
        if (!this.users.some(u => u.id === user.id)) this.users.push(user);
        this.userId = String(user.id);
        this.message = 'Account found. Choose a role to grant access to this site.';
      } catch (error) { this.error = error.message; }
    },
    async assign() {
      if (this.busy || !this.userId || !this.roleId) return;
      this.busy = true; this.error = ''; this.message = '';
      try {
        await Alpine.store('api').call('assign_site_role', {}, {user_id: Number(this.userId), role_id: Number(this.roleId)});
        await this.load(); this.message = 'Role assigned.';
      } catch (error) { this.error = error.message; }
      finally { this.busy = false; }
    },
    async revoke(assignment, user) {
      if (this.busy || !confirm(`Revoke ${this.roleName(assignment.role_id)} access for ${user.username}?`)) return;
      this.busy = true; this.error = ''; this.message = '';
      try {
        await Alpine.store('api').call('revoke_site_role', {id: assignment.id});
        await this.load(); this.message = 'Role revoked.';
      } catch (error) { this.error = error.message; }
      finally { this.busy = false; }
    }
  };
}

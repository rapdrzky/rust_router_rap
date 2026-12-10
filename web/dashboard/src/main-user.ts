import './global-app.css';
import { mount } from 'svelte';
import User from './User.svelte';

const target = document.getElementById('app');
if (target) mount(User, { target });
